//! Model discovery: one wiremock fixture per adapter with a listing endpoint,
//! typed errors for adapters without one, bounded and redacted failures, and
//! the parity rule that `model_discovery` is true exactly when `list_models`
//! is implemented.

use std::sync::Arc;

use kernel::connector::{LlmProviderAdapter, ModelSource};
use kernel::ConnectorError;
use serde_json::json;
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::anthropic::AnthropicAdapter;
use crate::azure_openai::AzureOpenAiAdapter;
use crate::deepseek::DeepseekAdapter;
use crate::gemini::GeminiAdapter;
use crate::groq::GroqAdapter;
use crate::huggingface::HuggingFaceAdapter;
use crate::local::LocalLlmAdapter;
use crate::openai::OpenAiAdapter;
use crate::openai_compatible::OpenAiCompatibleAdapter;
use crate::vllm::VllmAdapter;

async fn serve(server: &MockServer, route: &str, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn ids(adapter: &dyn LlmProviderAdapter) -> Vec<String> {
    let models = adapter.list_models().await.expect("listing");
    assert!(models
        .iter()
        .all(|model| model.source == ModelSource::Discovered));
    models.into_iter().map(|model| model.id).collect()
}

#[tokio::test]
async fn openai_lists_models_with_its_bearer_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .and(header("authorization", "Bearer sk-openai"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "object": "list",
            "data": [
                {"id": "gpt-4o", "object": "model", "created": 1, "owned_by": "system"},
                {"id": "o3", "object": "model", "created": 2, "owned_by": "system"}
            ]
        })))
        .mount(&server)
        .await;
    let adapter = OpenAiAdapter::new("sk-openai".into()).with_base_url(server.uri());
    assert!(adapter.capabilities().model_discovery);
    assert_eq!(ids(&adapter).await, ["gpt-4o", "o3"]);
}

#[tokio::test]
async fn groq_lists_models_and_reads_their_context_window() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/models",
        json!({"object": "list", "data": [
            {"id": "llama-3.3-70b-versatile", "object": "model", "context_window": 131072}
        ]}),
    )
    .await;
    let adapter = GroqAdapter::new("gsk".into()).with_base_url(server.uri());
    let models = adapter.list_models().await.unwrap();
    assert_eq!(models[0].id, "llama-3.3-70b-versatile");
    assert_eq!(models[0].context_window, Some(131072));
}

#[tokio::test]
async fn deepseek_lists_models() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/models",
        json!({"object": "list", "data": [
            {"id": "deepseek-chat", "object": "model", "owned_by": "deepseek"},
            {"id": "deepseek-reasoner", "object": "model", "owned_by": "deepseek"}
        ]}),
    )
    .await;
    let adapter = DeepseekAdapter::new("ds".into()).with_base_url(server.uri());
    assert_eq!(ids(&adapter).await, ["deepseek-chat", "deepseek-reasoner"]);
}

#[tokio::test]
async fn gemini_follows_pages_and_keeps_generate_content_models() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1beta/models"))
        .and(header("x-goog-api-key", "gem-key"))
        .and(query_param_is_missing("pageToken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [
                {"name": "models/gemini-2.5-pro", "inputTokenLimit": 1048576,
                 "outputTokenLimit": 65536,
                 "supportedGenerationMethods": ["generateContent", "countTokens"]},
                {"name": "models/text-embedding-004",
                 "supportedGenerationMethods": ["embedContent"]}
            ],
            "nextPageToken": "page-2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1beta/models"))
        .and(query_param("pageToken", "page-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [{"name": "models/gemini-2.5-flash",
                        "supportedGenerationMethods": ["generateContent"]}]
        })))
        .mount(&server)
        .await;
    let adapter = GeminiAdapter::new("gem-key".into()).with_base_url(server.uri());
    let models = adapter.list_models().await.unwrap();
    let names: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(names, ["gemini-2.5-pro", "gemini-2.5-flash"]);
    assert_eq!(models[0].context_window, Some(1048576));
    assert_eq!(models[0].capabilities.max_output_tokens, Some(65536));
}

#[tokio::test]
async fn anthropic_follows_pages_with_its_version_header() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .and(header("x-api-key", "ant-key"))
        .and(header("anthropic-version", "2023-06-01"))
        .and(query_param_is_missing("after_id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"type": "model", "id": "claude-opus-4-1",
                      "display_name": "Claude Opus 4.1", "created_at": "2025-08-05T00:00:00Z"}],
            "has_more": true, "first_id": "claude-opus-4-1", "last_id": "claude-opus-4-1"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .and(query_param("after_id", "claude-opus-4-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"type": "model", "id": "claude-sonnet-4-5"}],
            "has_more": false, "first_id": "claude-sonnet-4-5", "last_id": "claude-sonnet-4-5"
        })))
        .mount(&server)
        .await;
    let adapter = AnthropicAdapter::new("ant-key".into()).with_base_url(server.uri());
    assert_eq!(
        ids(&adapter).await,
        ["claude-opus-4-1", "claude-sonnet-4-5"]
    );
}

#[tokio::test]
async fn hugging_face_lists_models_only_through_the_chat_router() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/models",
        json!({"object": "list", "data": [{"id": "meta-llama/Llama-3.3-70B-Instruct"}]}),
    )
    .await;
    // The router mode sets its own base URL, so point it at the mock after.
    let router = HuggingFaceAdapter::new("hf".into())
        .with_chat_completions()
        .with_base_url(server.uri());
    assert!(router.capabilities().model_discovery);
    assert_eq!(ids(&router).await, ["meta-llama/Llama-3.3-70B-Instruct"]);
    let legacy = HuggingFaceAdapter::new("hf".into()).with_base_url(server.uri());
    assert!(!legacy.capabilities().model_discovery);
    assert!(matches!(
        legacy.list_models().await,
        Err(ConnectorError::Unsupported(_))
    ));
}

#[tokio::test]
async fn azure_has_no_model_listing_and_says_so() {
    let adapter = AzureOpenAiAdapter::new(
        "http://127.0.0.1:9".into(),
        "deployment".into(),
        "key".into(),
    );
    assert!(!adapter.capabilities().model_discovery);
    let error = adapter.list_models().await.unwrap_err();
    assert!(matches!(error, ConnectorError::Unsupported(_)), "{error}");
    assert!(!kernel::connector::is_transient(&error));
}

#[tokio::test]
async fn repeated_page_cursor_fails_instead_of_looping() {
    let server = MockServer::start().await;
    serve(
        &server,
        "/v1beta/models",
        json!({"models": [{"name": "models/a"}], "nextPageToken": "same"}),
    )
    .await;
    let adapter = GeminiAdapter::new("k".into()).with_base_url(server.uri());
    let error = adapter.list_models().await.unwrap_err().to_string();
    assert!(error.contains("repeated a page cursor"), "{error}");
}

#[tokio::test]
async fn oversized_malformed_and_rejected_listings_fail_with_redacted_errors() {
    let server = MockServer::start().await;
    let oversized = format!("{{\"data\":[{{\"id\":\"{}\"}}]}}", "x".repeat(9 << 20));
    Mock::given(method("GET"))
        .and(path("/big/models"))
        .respond_with(ResponseTemplate::new(200).set_body_string(oversized))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/bad/models"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json sk-leaked"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/shape/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"unexpected": true})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/denied/models"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": {"message": "invalid key"}, "api_key": "sk-leaked"
        })))
        .mount(&server)
        .await;
    let list = |route: &str| {
        let adapter = OpenAiAdapter::new("sk-leaked".into())
            .with_base_url(format!("{}/{route}", server.uri()));
        async move { adapter.list_models().await.unwrap_err() }
    };
    let big = list("big").await;
    assert!(big.to_string().contains("exceeds the 8 MiB limit"), "{big}");
    let bad = list("bad").await;
    assert!(bad.to_string().contains("is not valid JSON"), "{bad}");
    let shape = list("shape").await;
    assert!(matches!(shape, ConnectorError::ProtocolError(_)), "{shape}");
    let denied = list("denied").await;
    assert!(
        matches!(denied, ConnectorError::Authentication(_)),
        "{denied}"
    );
    for error in [big, bad, shape, denied] {
        assert!(!error.to_string().contains("sk-leaked"), "{error}");
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed_so_a_header_key_stays_put() {
    let server = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/models"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/models", elsewhere.uri())),
        )
        .mount(&server)
        .await;
    serve(&elsewhere, "/models", json!({"data": []})).await;
    let adapter = AnthropicAdapter::new("ant-key".into()).with_base_url(server.uri());
    assert!(adapter.list_models().await.is_err());
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

/// Every adapter a configuration can register reports `model_discovery`
/// exactly when `list_models` is implemented. (`on-device` is behind the
/// `candle` feature, needs a model file, and keeps the trait default: no
/// flag, typed unsupported error.)
#[tokio::test]
async fn model_discovery_flag_matches_list_models_for_every_adapter() {
    let server = MockServer::start().await;
    let listing = json!({"object": "list", "data": [{"id": "m"}], "has_more": false});
    serve(&server, "/models", listing).await;
    serve(
        &server,
        "/v1beta/models",
        json!({"models": [{"name": "models/m"}]}),
    )
    .await;
    serve(&server, "/api/tags", json!({"models": [{"name": "m"}]})).await;
    Mock::given(method("POST"))
        .and(path("/api/show"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let url = server.uri();
    let adapters: Vec<Arc<dyn LlmProviderAdapter>> = vec![
        Arc::new(OpenAiAdapter::new("k".into()).with_base_url(url.clone())),
        Arc::new(AnthropicAdapter::new("k".into()).with_base_url(url.clone())),
        Arc::new(GroqAdapter::new("k".into()).with_base_url(url.clone())),
        Arc::new(DeepseekAdapter::new("k".into()).with_base_url(url.clone())),
        Arc::new(GeminiAdapter::new("k".into()).with_base_url(url.clone())),
        Arc::new(VllmAdapter::new(String::new()).with_base_url(url.clone())),
        Arc::new(LocalLlmAdapter::new(url.clone(), "m".into())),
        Arc::new(HuggingFaceAdapter::new("k".into()).with_base_url(url.clone())),
        Arc::new(
            HuggingFaceAdapter::new("k".into())
                .with_chat_completions()
                .with_base_url(url.clone()),
        ),
        Arc::new(AzureOpenAiAdapter::new(url.clone(), "d".into(), "k".into())),
        Arc::new(OpenAiCompatibleAdapter::new(url.clone(), "m")),
        Arc::new(OpenAiCompatibleAdapter::glyd("m").with_base_url(url.clone())),
        Arc::new(OpenAiCompatibleAdapter::openrouter("k", "m").with_base_url(url.clone())),
        Arc::new(OpenAiCompatibleAdapter::llamacpp("m").with_base_url(url.clone())),
    ];
    for adapter in adapters {
        let advertised = adapter.capabilities().model_discovery;
        let listed = adapter.list_models().await;
        assert_eq!(
            advertised,
            listed.is_ok(),
            "{} ({}): flag {advertised}, list_models {listed:?}",
            adapter.name(),
            adapter.capabilities().api_family
        );
        if !advertised {
            assert!(matches!(listed, Err(ConnectorError::Unsupported(_))));
        }
    }
}
