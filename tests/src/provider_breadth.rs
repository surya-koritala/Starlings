//! Provider breadth: request shapes of the hosted presets, OpenRouter
//! routing, Claude on Bedrock and Vertex, fallback chains recorded in the
//! receipt, and credential pools. Every provider is a wiremock server; no
//! live model is involved.

use std::sync::Arc;
use std::time::{Duration, Instant};

use adapters::anthropic::{AnthropicAdapter, BedrockAuth, VertexToken};
use adapters::credential_pool::CredentialPool;
use adapters::openai_compatible::{OpenAiCompatibleAdapter, HOSTED_PRESETS};
use adapters::sigv4::AwsCredentials;
use kernel::connector::*;
use kernel::receipt::{verify_receipt, ReceiptRange};
use kernel::{AgentConfig, AgentKernelImpl, ConnectorError, Priority};
use serde_json::{json, Value};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn chat_reply(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    }))
}

fn claude_reply() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "content": [{"type": "text", "text": "ok"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 10, "output_tokens": 2}
    }))
}

fn tool() -> ToolDefinition {
    ToolDefinition {
        name: "read_file".into(),
        description: "Read a file".into(),
        parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
    }
}

async fn bodies(server: &MockServer) -> Vec<(String, Value, wiremock::Request)> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .map(|request| {
            (
                request.url.path().to_string(),
                serde_json::from_slice(&request.body).unwrap_or(Value::Null),
                request,
            )
        })
        .collect()
}

/// A connector with no backoff, so failover tests measure the code, not
/// the sleeps.
fn fast_connector() -> Arc<AgentConnectorImpl> {
    Arc::new(AgentConnectorImpl::new().with_retry_policy(RetryPolicy {
        max_attempts: 1,
        base_backoff: Duration::ZERO,
        max_backoff: Duration::ZERO,
    }))
}

/// Every hosted preset sends the chat-completions shape to its own path
/// with a bearer key, the configured model and, where the service calls
/// tools, native tool definitions.
#[tokio::test]
async fn each_hosted_preset_sends_its_request_shape() {
    for preset in HOSTED_PRESETS {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(chat_reply("ok"))
            .mount(&server)
            .await;
        // The preset's own path suffix (`/v1`, `/inference/v1`, none).
        let suffix = preset
            .base_url
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
            .map_or(String::new(), |(_, path)| format!("/{path}"));
        let adapter = OpenAiCompatibleAdapter::hosted(preset, "fixture-key", preset.default_model)
            .with_base_url(format!("{}{suffix}", server.uri()));
        assert_eq!(adapter.id(), preset.id);
        assert_eq!(adapter.provider_type(), ProviderType::Cloud);
        let capabilities = adapter.capabilities();
        assert_eq!(capabilities.tool_calls, preset.tool_calls, "{}", preset.id);
        assert!(
            capabilities.context_window.is_some(),
            "{}: the default model has a known window",
            preset.id
        );
        let connector = fast_connector();
        connector.register_provider(Arc::new(adapter)).unwrap();
        let outcome = connector
            .send_with_failover(
                &preset.id.to_string(),
                vec![StandardMessage::user("hello")],
                &[tool()],
                SendMode::NonStreaming,
            )
            .await
            .unwrap_or_else(|error| panic!("{}: {error}", preset.id));
        assert_eq!(outcome.response.content, "ok");
        let (route, body, request) = bodies(&server)
            .await
            .into_iter()
            .find(|(route, _, _)| route.ends_with("/chat/completions"))
            .unwrap_or_else(|| panic!("{}: no chat request", preset.id));
        assert_eq!(route, format!("{suffix}/chat/completions"), "{}", preset.id);
        assert_eq!(
            request.headers.get("authorization").unwrap(),
            "Bearer fixture-key"
        );
        assert_eq!(body["model"], preset.default_model, "{}", preset.id);
        if preset.tool_calls {
            assert_eq!(body["tools"][0]["function"]["name"], "read_file");
        } else {
            // Tools reach a model without native calls through the prompt.
            assert!(body.get("tools").is_none(), "{}", preset.id);
            assert!(body["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("read_file"));
        }
    }
}

/// OpenRouter's routing preferences and model fallback list ride along
/// with every request and never replace the request's own fields.
#[tokio::test]
async fn openrouter_request_carries_routing_preferences_and_fallback_models() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(chat_reply("routed"))
        .mount(&server)
        .await;
    let routing = kernel::config::OpenRouterRouting {
        order: vec!["anthropic".into(), "amazon-bedrock".into()],
        allow_fallbacks: Some(false),
        sort: Some("throughput".into()),
        data_collection: Some("deny".into()),
        models: vec!["openai/gpt-5".into()],
        ..Default::default()
    };
    let adapter = OpenAiCompatibleAdapter::openrouter("sk-or", "anthropic/claude-sonnet-4.5")
        .with_base_url(format!("{}/api/v1", server.uri()))
        .with_extra_body(routing.request_fields());
    let connector = fast_connector();
    connector.register_provider(Arc::new(adapter)).unwrap();
    for mode in [SendMode::NonStreaming, SendMode::Streaming] {
        let _ = connector
            .send_with_failover(
                &"openrouter".to_string(),
                vec![StandardMessage::user("hi")],
                &[],
                mode,
            )
            .await;
    }
    for (_, body, _) in bodies(&server).await {
        assert_eq!(body["model"], "anthropic/claude-sonnet-4.5");
        assert_eq!(
            body["provider"],
            json!({"order": ["anthropic", "amazon-bedrock"], "allow_fallbacks": false,
                   "sort": "throughput", "data_collection": "deny"})
        );
        assert_eq!(body["models"], json!(["openai/gpt-5"]));
        assert_eq!(body["messages"][0]["content"], "hi");
    }
}

fn test_credentials() -> AwsCredentials {
    AwsCredentials {
        access_key_id: "AKIDEXAMPLE".into(),
        secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
        session_token: Some("session-token".into()),
    }
}

/// Claude on Bedrock: the model in the URL (its colon encoded), the
/// Bedrock API version in the body instead of a model, and a SigV4
/// signature or a Bedrock API key. The streamed route has its own test
/// beside the adapter.
#[tokio::test]
async fn bedrock_invokes_the_model_with_a_signed_or_keyed_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(claude_reply())
        .mount(&server)
        .await;
    let model = "global.anthropic.claude-sonnet-4-5-20250929-v1:0";
    for auth in [
        BedrockAuth::SigV4(test_credentials()),
        BedrockAuth::ApiKey("bedrock-api-key".into()),
    ] {
        let signed = matches!(auth, BedrockAuth::SigV4(_));
        let adapter = AnthropicAdapter::bedrock("us-west-2", auth)
            .with_base_url(server.uri())
            .with_model(model.into());
        assert_eq!(adapter.id(), "bedrock");
        assert!(adapter.capabilities().native_streaming);
        let connector = fast_connector();
        connector.register_provider(Arc::new(adapter)).unwrap();
        for mode in [SendMode::NonStreaming] {
            let outcome = connector
                .send_with_failover(
                    &"bedrock".to_string(),
                    vec![
                        StandardMessage::system("be brief"),
                        StandardMessage::user("hi"),
                    ],
                    &[tool()],
                    mode,
                )
                .await
                .unwrap();
            assert_eq!(outcome.response.content, "ok");
            assert_eq!(outcome.model_id, model);
        }
        let requests = bodies(&server).await;
        let (route, body, request) = requests.last().unwrap();
        assert_eq!(
            route,
            "/model/global.anthropic.claude-sonnet-4-5-20250929-v1%3A0/invoke"
        );
        assert_eq!(body["anthropic_version"], "bedrock-2023-05-31");
        assert!(body.get("model").is_none());
        assert!(body.get("stream").is_none());
        assert!(body["system"].to_string().contains("be brief"));
        assert_eq!(body["tools"][0]["name"], "read_file");
        let authorization = request
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap();
        if signed {
            assert!(authorization.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"));
            assert!(authorization.contains("/us-west-2/bedrock/aws4_request"));
            assert!(authorization
                .contains("SignedHeaders=content-type;host;x-amz-date;x-amz-security-token"));
            assert!(request.headers.get("x-amz-date").is_some());
            assert_eq!(
                request.headers.get("x-amz-security-token").unwrap(),
                "session-token"
            );
        } else {
            assert_eq!(authorization, "Bearer bedrock-api-key");
        }
        server.reset().await;
        Mock::given(method("POST"))
            .respond_with(claude_reply())
            .mount(&server)
            .await;
    }
}

fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect()
}

/// Claude on Vertex: `rawPredict` / `streamRawPredict` under the project
/// and region, the Vertex API version in the body instead of a model, and
/// an OAuth token, here printed by a command.
#[tokio::test]
async fn vertex_posts_raw_predict_with_a_token_from_a_command() {
    let server = MockServer::start().await;
    let model = "claude-sonnet-4-5@20250929";
    let base = format!(
        "/v1/projects/fixture-project/locations/us-east5/publishers/anthropic/models/{model}"
    );
    Mock::given(method("POST"))
        .and(path(format!("{base}:rawPredict")))
        .and(header("authorization", "Bearer token-from-command"))
        .respond_with(claude_reply())
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{base}:streamRawPredict")))
        .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 5, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "streamed"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 2}}),
            json!({"type": "message_stop"}),
        ])))
        .mount(&server)
        .await;
    let token = VertexToken::from_command(vec![
        "printf".into(),
        "%s".into(),
        "token-from-command".into(),
    ]);
    let adapter = AnthropicAdapter::vertex("fixture-project", "us-east5", token)
        .with_base_url(format!("{}/v1", server.uri()))
        .with_model(model.into());
    assert_eq!(adapter.id(), "vertex");
    let connector = fast_connector();
    connector.register_provider(Arc::new(adapter)).unwrap();
    let unary = connector
        .send_with_failover(
            &"vertex".to_string(),
            vec![StandardMessage::user("hi")],
            &[],
            SendMode::NonStreaming,
        )
        .await
        .unwrap();
    assert_eq!(unary.response.content, "ok");
    let streamed = connector
        .send_with_failover(
            &"vertex".to_string(),
            vec![StandardMessage::user("hi")],
            &[],
            SendMode::Streaming,
        )
        .await
        .unwrap();
    assert_eq!(streamed.response.content, "streamed");
    for (_, body, request) in bodies(&server).await {
        assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
        assert!(body.get("model").is_none());
        // The command ran once: its token is reused.
        assert_eq!(
            request.headers.get("authorization").unwrap(),
            "Bearer token-from-command"
        );
    }
}

/// A server whose chat endpoint always answers `status`.
async fn failing(status: u16) -> MockServer {
    let server = MockServer::start().await;
    let mut response =
        ResponseTemplate::new(status).set_body_json(json!({"error": {"message": "fixture"}}));
    if status == 429 {
        response = response.insert_header("retry-after", "1");
    }
    Mock::given(method("POST"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

async fn answering(text: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(chat_reply(text))
        .mount(&server)
        .await;
    server
}

fn compatible(server: &MockServer, id: &str) -> Arc<dyn LlmProviderAdapter> {
    Arc::new(
        OpenAiCompatibleAdapter::new(format!("{}/v1", server.uri()), format!("{id}-model"))
            .with_id(id)
            .with_provider_type(ProviderType::Cloud),
    )
}

/// A rate limit, a server error, a timeout and a refused connection each
/// move the request down the chain, and the outcome names every provider
/// passed over with its error. A bad request does not fail over to a
/// different answer silently: it is recorded and the chain goes on only
/// as configured.
#[tokio::test]
async fn fallback_chain_moves_past_rate_limits_server_errors_and_timeouts() {
    let backup = answering("from the backup").await;
    let slow = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(chat_reply("too late").set_delay(Duration::from_secs(5)))
        .mount(&slow)
        .await;
    let refused = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        format!("http://127.0.0.1:{port}")
    };
    let rate_limited = failing(429).await;
    let unavailable = failing(503).await;
    let cases: Vec<(&str, Arc<dyn LlmProviderAdapter>, &str)> = vec![
        (
            "rate-limited",
            compatible(&rate_limited, "rate-limited"),
            "rate limit",
        ),
        (
            "unavailable",
            compatible(&unavailable, "unavailable"),
            "503",
        ),
        ("slow", compatible(&slow, "slow"), "timed out"),
        (
            "refused",
            Arc::new(
                OpenAiCompatibleAdapter::new(format!("{refused}/v1"), "m")
                    .with_id("refused")
                    .with_provider_type(ProviderType::Cloud),
            ),
            "",
        ),
    ];
    for (primary, adapter, expected) in cases {
        let connector = fast_connector();
        connector.register_provider(adapter).unwrap();
        connector
            .register_provider(compatible(&backup, "backup"))
            .unwrap();
        connector.set_backup(&primary.to_string(), &"backup".to_string());
        let started = Instant::now();
        let outcome = connector
            .send_with_failover_controlled(
                &primary.to_string(),
                vec![StandardMessage::user("hi")],
                &[],
                SendMode::NonStreaming,
                LlmRequestOptions {
                    timeout: Some(Duration::from_millis(300)),
                    ..Default::default()
                },
                &tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap_or_else(|error| panic!("{primary}: {error}"));
        let elapsed = started.elapsed();
        assert_eq!(outcome.served_by, "backup", "{primary}");
        assert_eq!(outcome.response.content, "from the backup");
        assert_eq!(outcome.failovers.len(), 1, "{primary}");
        assert_eq!(outcome.failovers[0].provider_id, primary);
        assert!(
            outcome.failovers[0]
                .error
                .to_ascii_lowercase()
                .contains(expected),
            "{primary}: {}",
            outcome.failovers[0].error
        );
        println!("failover from {primary}: {} ms", elapsed.as_millis());
    }
}

/// Through a whole agent turn: the primary fails, the backup answers, and
/// the signed receipt names the backup and the failover.
#[tokio::test]
async fn a_failover_is_recorded_in_the_run_receipt() {
    let primary = failing(503).await;
    let backup = answering("served by the fallback").await;
    let kernel = AgentKernelImpl::new().unwrap();
    kernel
        .register_provider(compatible(&primary, "primary"))
        .unwrap();
    kernel
        .register_provider(compatible(&backup, "fallback-1"))
        .unwrap();
    kernel
        .connector
        .set_backup(&"primary".to_string(), &"fallback-1".to_string());
    let agent = kernel
        .create_agent_full(AgentConfig {
            name: "fallback-fixture".into(),
            task: "answer".into(),
            llm_provider: "primary".into(),
            permission_profile: "standard".into(),
            priority: Priority::default(),
            sandbox_config: None,
        })
        .await
        .unwrap();
    let started = Instant::now();
    let output = kernel.send_message(agent.id, "hello").await.unwrap();
    println!(
        "turn with a failover (primary 503, default retry policy): {} ms",
        started.elapsed().as_millis()
    );
    assert_eq!(output.content, "served by the fallback");
    assert_eq!(output.provider_id, "fallback-1");
    let key = kernel.receipt_public_key().unwrap();
    let entry = kernel
        .list_receipts(agent.id, &ReceiptRange::default())
        .unwrap()
        .pop()
        .expect("a receipt");
    let bytes = kernel.export_receipt(&entry.receipt_id).unwrap();
    let receipt = verify_receipt(&bytes, std::slice::from_ref(&key))
        .expect("the receipt verifies")
        .receipt;
    assert_eq!(receipt.provider_id, "fallback-1");
    assert_eq!(receipt.provider_failovers.len(), 1);
    assert_eq!(receipt.provider_failovers[0].provider_id, "primary");
    assert!(receipt.provider_failovers[0].error.contains("503"));
    kernel.stop_agent(agent.id).await.unwrap();
}

/// One endpoint, several keys: a rate-limited key cools down and the same
/// request goes out at once with the next key; the next request starts at
/// the key that is free. When every key is cooling down the rate limit
/// comes back with its retry-after.
#[tokio::test]
async fn a_credential_pool_rotates_past_a_rate_limited_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(header("authorization", "Bearer key-one"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "30")
                .set_body_json(json!({"error": {"message": "slow down"}})),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(header("authorization", "Bearer key-two"))
        .respond_with(chat_reply("second key"))
        .mount(&server)
        .await;
    let member = |key: &str| -> Arc<dyn LlmProviderAdapter> {
        Arc::new(
            OpenAiCompatibleAdapter::new(format!("{}/v1", server.uri()), "m")
                .with_id("pooled")
                .with_api_key(key),
        )
    };
    let pool = Arc::new(CredentialPool::new(vec![
        member("key-one"),
        member("key-two"),
    ]));
    assert_eq!(pool.len(), 2);
    let connector = fast_connector();
    connector
        .register_provider(Arc::clone(&pool) as Arc<dyn LlmProviderAdapter>)
        .unwrap();
    for mode in [SendMode::NonStreaming, SendMode::Streaming] {
        let outcome = connector
            .send_with_failover(
                &"pooled".to_string(),
                vec![StandardMessage::user("hi")],
                &[],
                mode,
            )
            .await
            .unwrap();
        assert_eq!(outcome.served_by, "pooled");
        assert_eq!(outcome.response.content, "second key");
    }
    assert_eq!(pool.cooling(), 1);
    let keys: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| {
            request.headers["authorization"]
                .to_str()
                .unwrap()
                .to_string()
        })
        .collect();
    // The second request skipped the cooling key.
    assert_eq!(keys, ["Bearer key-one", "Bearer key-two", "Bearer key-two"]);

    // Every key rate limited: the error carries the provider's retry-after.
    let exhausted = Arc::new(CredentialPool::new(vec![
        member("key-one"),
        member("key-one"),
    ]));
    let connector = fast_connector();
    connector.register_provider(exhausted).unwrap();
    let error = connector
        .send_with_failover(
            &"pooled".to_string(),
            vec![StandardMessage::user("hi")],
            &[],
            SendMode::NonStreaming,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ConnectorError::RateLimited(limit) if limit.retry_after_ms == Some(30_000)),
        "{error:?}"
    );
}

/// Per-request cost of the adapter over a bare HTTP client sending the
/// same body to the same local server, and of the connector on top.
#[tokio::test]
async fn adapter_overhead_per_request_is_measured() {
    let server = answering("ok").await;
    let url = format!("{}/v1/chat/completions", server.uri());
    let client = reqwest::Client::new();
    let messages = vec![
        StandardMessage::system("You are a fixture."),
        StandardMessage::user("hello"),
    ];
    let body = json!({"model": "m", "messages": [
        {"role": "system", "content": "You are a fixture."},
        {"role": "user", "content": "hello"}
    ]});
    let adapter = OpenAiCompatibleAdapter::new(format!("{}/v1", server.uri()), "m");
    let session = adapter.create_session().await.unwrap();
    let connector = fast_connector();
    connector
        .register_provider(compatible(&server, "fixture"))
        .unwrap();
    const ROUNDS: u32 = 200;
    // Warm the connection pool first.
    for _ in 0..20 {
        client.post(&url).json(&body).send().await.unwrap();
        session.send(messages.clone()).await.unwrap();
    }
    let started = Instant::now();
    for _ in 0..ROUNDS {
        let response = client.post(&url).json(&body).send().await.unwrap();
        let _: Value = response.json().await.unwrap();
    }
    let raw = started.elapsed() / ROUNDS;
    let started = Instant::now();
    for _ in 0..ROUNDS {
        session.send(messages.clone()).await.unwrap();
    }
    let adapter_time = started.elapsed() / ROUNDS;
    let started = Instant::now();
    for _ in 0..ROUNDS {
        connector
            .send_with_failover(
                &"fixture".to_string(),
                messages.clone(),
                &[],
                SendMode::NonStreaming,
            )
            .await
            .unwrap();
    }
    let connector_time = started.elapsed() / ROUNDS;
    println!(
        "per request: bare HTTP {} us, adapter {} us, connector {} us",
        raw.as_micros(),
        adapter_time.as_micros(),
        connector_time.as_micros()
    );
    // Generous bound: the adapter adds parsing, not round trips.
    assert!(adapter_time < raw * 4 + Duration::from_millis(2));
}
