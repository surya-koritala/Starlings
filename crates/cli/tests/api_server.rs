//! The HTTP API server (`starlings_cli::api_server`) against a real kernel
//! and conversation hub with a scripted model: requests in the shapes a
//! stock OpenAI client sends (`tests/fixtures/openai`), answers checked
//! against the fields such a client reads, and the sessions and jobs
//! routes.

mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use starlings_cli::api_server::{ApiServer, ApiSettings};
use support::{Reply, Rig, PROVIDER};

const KEY: &str = "test-key-0123456789abcdef";

struct Api {
    base: String,
    client: reqwest::Client,
    _server: Arc<ApiServer>,
}

fn fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/openai")
        .join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Every field a stock client reads from an object of `kind` is there.
fn assert_shape(kind: &str, value: &Value) {
    for name in fixture("required_fields.json")[kind].as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert!(value.get(name).is_some(), "{kind} has no `{name}`: {value}");
    }
}

async fn api_with(rig: &Rig, change: impl FnOnce(&mut ApiSettings)) -> Api {
    let config = kernel::config::Config {
        data_dir: rig.data_dir.clone(),
        llm_provider: PROVIDER.into(),
        default_model: "scripted-model".into(),
        setup_complete: true,
        ..kernel::config::Config::default()
    };
    let mut settings = ApiSettings {
        key: Some(KEY.into()),
        key_env: "STARLINGS_API_KEY_UNSET_IN_TESTS".into(),
        workspace: Some(rig.workspace.clone()),
        heartbeat_seconds: 0,
        ..ApiSettings::default()
    };
    change(&mut settings);
    let server = ApiServer::new(
        Arc::clone(&rig.kernel),
        rig.hub.clone(),
        config,
        rig.data_dir.join("config.toml"),
        settings,
        None,
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(Arc::clone(&server).serve(listener));
    Api {
        base,
        client: reqwest::Client::new(),
        _server: server,
    }
}

async fn api(rig: &Rig) -> Api {
    api_with(rig, |_| {}).await
}

impl Api {
    /// A request with the headers a stock OpenAI client sends.
    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(KEY);
        for (name, value) in fixture("client_headers.json").as_object().unwrap() {
            request = request.header(name, value.as_str().unwrap());
        }
        request
    }

    async fn post(&self, path: &str, body: &Value) -> reqwest::Response {
        self.request(reqwest::Method::POST, path)
            .json(body)
            .send()
            .await
            .unwrap()
    }

    async fn post_json(&self, path: &str, body: &Value) -> Value {
        let response = self.post(path, body).await;
        let status = response.status();
        let value: Value = response.json().await.unwrap();
        assert!(status.is_success(), "{path}: {status} {value}");
        value
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let response = self
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: &Value) -> (u16, Value) {
        let response = self.request(method, path).json(body).send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }
}

/// The events of a finished stream: `(event name, data)`. `[DONE]` is
/// `("", "[DONE]")`; comments are `(":", text)`.
fn events(body: &str) -> Vec<(String, Value)> {
    body.split("\n\n")
        .filter(|block| !block.trim().is_empty())
        .map(|block| {
            let mut name = String::new();
            let mut data = Value::Null;
            for line in block.lines() {
                if let Some(rest) = line.strip_prefix("event: ") {
                    name = rest.to_string();
                } else if let Some(rest) = line.strip_prefix("data: ") {
                    data = serde_json::from_str(rest).unwrap_or_else(|_| json!(rest));
                } else if let Some(rest) = line.strip_prefix(": ") {
                    name = ":".into();
                    data = json!(rest);
                }
            }
            (name, data)
        })
        .collect()
}

fn session_of(response: &reqwest::Response) -> String {
    response
        .headers()
        .get("x-starlings-session-id")
        .expect("a session header")
        .to_str()
        .unwrap()
        .to_string()
}

fn last_transcript(rig: &Rig) -> Vec<(String, String)> {
    rig.recorder
        .transcripts
        .lock()
        .unwrap()
        .last()
        .cloned()
        .unwrap()
}

fn said(transcript: &[(String, String)], role: &str, text: &str) -> bool {
    transcript
        .iter()
        .any(|(by, content)| by == role && content.contains(text))
}

#[tokio::test]
async fn requests_need_the_key_and_errors_have_the_openai_shape() {
    let rig = Rig::new(|_| Reply::Text("unused".into())).await;
    let api = api(&rig).await;
    let open = api
        .client
        .get(format!("{}/health", api.base))
        .send()
        .await
        .unwrap();
    assert_eq!(open.status(), 200);
    for key in [None, Some("wrong-key")] {
        let mut request = api.client.get(format!("{}/v1/models", api.base));
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 401);
        let body: Value = response.json().await.unwrap();
        assert_shape("error", &body["error"]);
        assert_eq!(body["error"]["code"], "invalid_api_key");
    }
    let (status, body) = api.get("/v1/no-such-route").await;
    assert_eq!(status, 404);
    assert_shape("error", &body["error"]);
    let (status, body) = api
        .send(reqwest::Method::POST, "/v1/chat/completions", &json!({}))
        .await;
    assert_eq!(status, 400);
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert!(rig.recorder.prompts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_chat_completion_is_an_agent_turn_in_the_client_shape() {
    let rig = Rig::new(|_| Reply::Text("Hello there.".into())).await;
    let api = api(&rig).await;
    let response = api
        .post(
            "/v1/chat/completions",
            &fixture("chat_completion_request.json"),
        )
        .await;
    assert_eq!(response.status(), 200);
    let session = session_of(&response);
    let body: Value = response.json().await.unwrap();
    assert_shape("chat.completion", &body);
    assert_shape("chat.completion.choice", &body["choices"][0]);
    assert_shape("chat.completion.message", &body["choices"][0]["message"]);
    assert_shape("chat.completion.usage", &body["usage"]);
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["model"], "starlings");
    assert!(body["id"].as_str().unwrap().starts_with("chatcmpl-"));
    assert_eq!(body["choices"][0]["message"]["role"], "assistant");
    assert_eq!(body["choices"][0]["message"]["content"], "Hello there.");
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    assert_eq!(body["usage"]["prompt_tokens"], 1000);
    assert_eq!(body["starlings"]["session_id"], session);
    let transcript = last_transcript(&rig);
    assert!(said(&transcript, "system", "Be brief."), "{transcript:?}");
    assert!(said(&transcript, "user", "Say hello."));
}

#[tokio::test]
async fn a_streamed_chat_completion_sends_chunks_then_usage_then_done() {
    let rig = Rig::new(|_| Reply::stream(5, &["Hel", "lo ", "world"], 2)).await;
    let api = api(&rig).await;
    let response = api
        .post(
            "/v1/chat/completions",
            &fixture("chat_completion_stream_request.json"),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert!(response.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/event-stream"));
    let events = events(&response.text().await.unwrap());
    let chunks: Vec<&Value> = events
        .iter()
        .filter(|(name, data)| name.is_empty() && data.is_object())
        .map(|(_, data)| data)
        .collect();
    for chunk in &chunks {
        assert_shape("chat.completion.chunk", chunk);
        assert_eq!(chunk["object"], "chat.completion.chunk");
    }
    assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
    let text: String = chunks
        .iter()
        .filter_map(|chunk| chunk["choices"][0]["delta"]["content"].as_str())
        .collect();
    assert_eq!(text, "Hello world");
    let finish = chunks
        .iter()
        .find(|chunk| chunk["choices"][0]["finish_reason"] == "stop")
        .expect("a finish chunk");
    assert_eq!(finish["choices"][0]["delta"], json!({}));
    let usage = chunks.last().unwrap();
    assert_eq!(usage["choices"], json!([]));
    assert_shape("chat.completion.usage", &usage["usage"]);
    assert_eq!(events.last().unwrap().1, "[DONE]");
}

#[tokio::test]
async fn the_turn_runs_the_agents_tools_and_reports_them() {
    let rig = Rig::new(|call| {
        if call.tool_results.is_empty() {
            Reply::Tool("list_directory", json!({"path": "."}))
        } else {
            Reply::Text(format!("I saw: {}", call.tool_results.join(" ")))
        }
    })
    .await;
    std::fs::write(rig.workspace.join("notes.txt"), "x").unwrap();
    let api = api_with(&rig, |settings| settings.tool_progress = "comment".into()).await;
    let body = api
        .post_json(
            "/v1/chat/completions",
            &json!({"model": "starlings", "messages": [{"role": "user", "content": "what is here?"}]}),
        )
        .await;
    let content = body["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(content.contains("notes.txt"), "{body}");
    assert_eq!(body["starlings"]["tool_calls"][0]["name"], "list_directory");
    assert_eq!(body["starlings"]["tool_calls"][0]["decision"], "allowed");
    // A stream reports the same call in a comment every client ignores.
    let response = api
        .post(
            "/v1/chat/completions",
            &json!({"stream": true, "messages": [{"role": "user", "content": "and again?"}]}),
        )
        .await;
    let events = events(&response.text().await.unwrap());
    assert!(
        events
            .iter()
            .any(|(name, data)| name == ":"
                && data.as_str().unwrap().starts_with("tool list_directory")),
        "{events:?}"
    );
    assert_eq!(events.last().unwrap().1, "[DONE]");
}

#[tokio::test]
async fn a_conversation_is_continued_and_an_unseen_history_is_restored() {
    let rig = Rig::new(|call| Reply::Text(format!("answer to {}", call.prompt))).await;
    let api = api(&rig).await;
    let first = api
        .post(
            "/v1/chat/completions",
            &json!({"messages": [{"role": "user", "content": "alpha"}]}),
        )
        .await;
    let session = session_of(&first);
    let _: Value = first.json().await.unwrap();
    // The client repeats the conversation, as chat clients do.
    let second = api
        .post(
            "/v1/chat/completions",
            &json!({"messages": [
                {"role": "user", "content": "alpha"},
                {"role": "assistant", "content": "answer to alpha"},
                {"role": "user", "content": "beta"},
            ]}),
        )
        .await;
    assert_eq!(session_of(&second), session);
    let transcript = last_transcript(&rig);
    assert_eq!(
        transcript
            .iter()
            .filter(|(role, text)| role == "user" && text.contains("alpha"))
            .count(),
        1,
        "{transcript:?}"
    );
    assert!(said(&transcript, "assistant", "answer to alpha"));
    // The same opening again is a new conversation.
    let again = api
        .post(
            "/v1/chat/completions",
            &json!({"messages": [{"role": "user", "content": "alpha"}]}),
        )
        .await;
    assert_ne!(session_of(&again), session);
    // A history this server never saw is given to the model.
    let unseen = api
        .post(
            "/v1/chat/completions",
            &json!({"messages": [
                {"role": "user", "content": "an old question"},
                {"role": "assistant", "content": "an old answer"},
                {"role": "user", "content": "gamma"},
            ]}),
        )
        .await;
    assert_eq!(unseen.status(), 200);
    let transcript = last_transcript(&rig);
    assert!(
        said(&transcript, "user", "an old question"),
        "{transcript:?}"
    );
    assert!(said(&transcript, "assistant", "an old answer"));
    assert_eq!(transcript.last().unwrap().1, "gamma");
    // The session header continues a conversation by id.
    let named = api
        .request(reqwest::Method::POST, "/v1/chat/completions")
        .header("X-Starlings-Session-Id", &session)
        .json(&json!({"messages": [{"role": "user", "content": "delta"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(session_of(&named), session);
    assert!(said(&last_transcript(&rig), "user", "beta"));
}

#[tokio::test]
async fn responses_are_stored_continued_branched_and_deleted() {
    let rig = Rig::new(|call| Reply::Text(format!("re: {}", call.prompt))).await;
    let api = api(&rig).await;
    let first = api
        .post_json("/v1/responses", &fixture("responses_request.json"))
        .await;
    assert_shape("response", &first);
    assert_shape("response.output.message", &first["output"][0]);
    assert_shape("response.output_text", &first["output"][0]["content"][0]);
    assert_shape("response.usage", &first["usage"]);
    assert_eq!(first["object"], "response");
    assert_eq!(first["status"], "completed");
    assert_eq!(
        first["output"][0]["content"][0]["text"],
        "re: What is the plan?"
    );
    assert_eq!(first["output_text"], "re: What is the plan?");
    assert_eq!(first["metadata"]["ticket"], "42");
    let first_id = first["id"].as_str().unwrap();
    assert!(first_id.starts_with("resp_"));
    assert!(said(
        &last_transcript(&rig),
        "system",
        "Answer in one line."
    ));

    let (status, stored) = api.get(&format!("/v1/responses/{first_id}")).await;
    assert_eq!(status, 200);
    assert_eq!(stored, first);

    let second = api
        .post_json(
            "/v1/responses",
            &json!({"input": "second", "previous_response_id": first_id}),
        )
        .await;
    assert_eq!(second["previous_response_id"], first_id);
    assert_eq!(
        second["starlings"]["session_id"],
        first["starlings"]["session_id"]
    );
    assert!(said(&last_transcript(&rig), "user", "What is the plan?"));

    // The first response again: a branch that never saw "second".
    let branch = api
        .post_json(
            "/v1/responses",
            &json!({"input": "third", "previous_response_id": first_id}),
        )
        .await;
    assert_ne!(
        branch["starlings"]["session_id"],
        first["starlings"]["session_id"]
    );
    let transcript = last_transcript(&rig);
    assert!(
        said(&transcript, "user", "What is the plan?"),
        "{transcript:?}"
    );
    assert!(said(&transcript, "assistant", "re: What is the plan?"));
    assert!(!said(&transcript, "user", "second"), "{transcript:?}");

    let (status, body) = api
        .send(
            reqwest::Method::POST,
            "/v1/responses",
            &json!({"input": "x", "previous_response_id": "resp_missing"}),
        )
        .await;
    assert_eq!(status, 404, "{body}");

    let (status, deleted) = api
        .send(
            reqwest::Method::DELETE,
            &format!("/v1/responses/{first_id}"),
            &json!({}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(deleted["deleted"], true);
    assert_eq!(api.get(&format!("/v1/responses/{first_id}")).await.0, 404);
}

#[tokio::test]
async fn a_streamed_response_sends_the_typed_events_in_order() {
    let rig = Rig::new(|_| Reply::stream(5, &["one ", "two"], 2)).await;
    let api = api(&rig).await;
    let response = api
        .post("/v1/responses", &json!({"input": "count", "stream": true}))
        .await;
    assert_eq!(response.status(), 200);
    let events = events(&response.text().await.unwrap());
    let names: Vec<&str> = events
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| *name != ":")
        .collect();
    assert_eq!(
        names,
        [
            "response.created",
            "response.in_progress",
            "response.output_item.added",
            "response.content_part.added",
            "response.output_text.delta",
            "response.output_text.delta",
            "response.output_text.done",
            "response.content_part.done",
            "response.output_item.done",
            "response.completed",
        ]
    );
    for (index, (name, data)) in events.iter().enumerate() {
        assert_eq!(data["type"], name.as_str());
        assert_eq!(data["sequence_number"], index);
    }
    let done = &events.last().unwrap().1["response"];
    assert_shape("response", done);
    assert_eq!(done["output_text"], "one two");
    let id = done["id"].as_str().unwrap();
    assert_eq!(api.get(&format!("/v1/responses/{id}")).await.1["id"], id);
}

#[tokio::test]
async fn a_failed_turn_is_an_error_not_an_empty_answer() {
    let rig = Rig::new(|_| Reply::Text("fine".into())).await;
    let api = api(&rig).await;
    let (status, body) = api
        .send(
            reqwest::Method::POST,
            "/v1/chat/completions",
            &json!({"messages": [{"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "data:image/bmp;base64,AAAA"}},
            ]}]}),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_shape("error", &body["error"]);
    let unknown = api
        .request(reqwest::Method::POST, "/v1/chat/completions")
        .header("X-Starlings-Session-Id", uuid::Uuid::new_v4().to_string())
        .json(&json!({"messages": [{"role": "user", "content": "hi"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), 404);
}

#[tokio::test]
async fn models_capabilities_skills_and_toolsets_are_listed() {
    let rig = Rig::new(|_| Reply::Text("unused".into())).await;
    let api = api(&rig).await;
    let (status, models) = api.get("/v1/models").await;
    assert_eq!(status, 200);
    assert_eq!(models["object"], "list");
    let ids: Vec<&str> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| {
            assert_shape("model", model);
            model["id"].as_str().unwrap()
        })
        .collect();
    assert_eq!(ids, ["starlings", "scripted-model"]);
    assert_eq!(api.get("/v1/models/starlings").await.1["object"], "model");
    assert_eq!(api.get("/v1/models/gpt-unknown").await.0, 404);
    let (_, capabilities) = api.get("/v1/capabilities").await;
    assert_eq!(capabilities["features"]["responses"], true);
    assert!(capabilities["endpoints"].as_array().unwrap().len() > 20);
    let (status, skills) = api.get("/v1/skills").await;
    assert_eq!(status, 200);
    assert!(skills["data"].is_array());
    let (_, toolsets) = api.get("/v1/toolsets").await;
    let read = toolsets["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|set| set["name"] == "read")
        .expect("a read toolset");
    assert!(read["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "read_file"));
    let (status, health) = api.get("/health/detailed").await;
    assert_eq!(status, 200);
    assert_eq!(health["model"], "scripted-model");
}

#[tokio::test]
async fn sessions_are_created_listed_chatted_with_renamed_forked_and_deleted() {
    let rig = Rig::new(|call| Reply::stream(2, &["echo ", call.prompt.as_str()], 1)).await;
    let api = api(&rig).await;
    let (status, session) = api
        .send(
            reqwest::Method::POST,
            "/api/sessions",
            &json!({"title": "Planning", "instructions": "Speak plainly."}),
        )
        .await;
    assert_eq!(status, 201, "{session}");
    let id = session["id"].as_str().unwrap().to_string();
    assert_eq!(session["title"], "Planning");

    let result = api
        .post_json(
            &format!("/api/sessions/{id}/chat"),
            &json!({"input": "one"}),
        )
        .await;
    assert_eq!(result["content"], "echo one");
    assert_eq!(result["stop_reason"], "completed");
    assert!(said(&last_transcript(&rig), "system", "Speak plainly."));

    let stream = api
        .post(
            &format!("/api/sessions/{id}/chat/stream"),
            &json!({"message": "two"}),
        )
        .await;
    let events = events(&stream.text().await.unwrap());
    let names: Vec<&str> = events.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names.first(), Some(&"turn"));
    assert!(names.contains(&"agent_message_delta"), "{names:?}");
    assert!(names.contains(&"turn_completed"));
    assert_eq!(events.last().unwrap().0, "done");
    assert_eq!(events.last().unwrap().1["content"], "echo two");

    let (_, messages) = api
        .get(&format!("/api/sessions/{id}/messages?limit=10"))
        .await;
    let roles: Vec<&str> = messages["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
    let first = messages["data"][0]["id"].as_u64().unwrap();
    let (_, message) = api
        .get(&format!("/api/sessions/{id}/messages/{first}"))
        .await;
    assert_eq!(message["content"], "one");

    let (status, renamed) = api
        .send(
            reqwest::Method::PATCH,
            &format!("/api/sessions/{id}"),
            &json!({"title": "Renamed"}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(renamed["title"], "Renamed");

    let fork = api
        .post_json(&format!("/api/sessions/{id}/fork"), &json!({}))
        .await;
    let fork_id = fork["id"].as_str().unwrap().to_string();
    assert_ne!(fork_id, id);
    assert_eq!(fork["forked_from"], id);
    api.post_json(
        &format!("/api/sessions/{fork_id}/chat"),
        &json!({"input": "three"}),
    )
    .await;
    assert!(said(&last_transcript(&rig), "user", "one"));

    let (_, list) = api.get("/api/sessions").await;
    let listed: Vec<&str> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["id"].as_str().unwrap())
        .collect();
    assert!(listed.contains(&id.as_str()) && listed.contains(&fork_id.as_str()));

    let (status, deleted) = api
        .send(
            reqwest::Method::DELETE,
            &format!("/api/sessions/{id}"),
            &json!({}),
        )
        .await;
    assert_eq!(status, 200, "{deleted}");
    assert_eq!(api.get(&format!("/api/sessions/{id}")).await.0, 404);
    let (_, list) = api.get("/api/sessions").await;
    assert!(!list["data"]
        .as_array()
        .unwrap()
        .iter()
        .any(|session| session["id"] == id.as_str()));
}

/// Read events of a live stream until one named `name` arrives.
async fn next_event(response: &mut reqwest::Response, buffer: &mut String, name: &str) -> Value {
    loop {
        while let Some(end) = buffer.find("\n\n") {
            let block: String = buffer.drain(..end + 2).collect();
            if let Some((found, data)) = events(&block).into_iter().next() {
                if found == name {
                    return data;
                }
            }
        }
        let chunk = tokio::time::timeout(Duration::from_secs(30), response.chunk())
            .await
            .expect("the stream stalled")
            .unwrap()
            .expect("the stream ended first");
        buffer.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn an_interactive_session_answers_an_approval_exactly_once() {
    let rig = Rig::new(|call| {
        if call.tool_results.is_empty() {
            Reply::Tool("delete_file", json!({"path": "victim.txt"}))
        } else {
            Reply::Text("deleted it".into())
        }
    })
    .await;
    let victim = rig.workspace.join("victim.txt");
    std::fs::write(&victim, "x").unwrap();
    let api = api_with(&rig, |settings| {
        settings.permission_profile = Some("elevated".into());
    })
    .await;
    let (_, session) = api
        .send(reqwest::Method::POST, "/api/sessions", &json!({}))
        .await;
    let id = session["id"].as_str().unwrap().to_string();

    // A client that cannot answer: the call is refused and nothing changes.
    let headless = api
        .post_json(
            &format!("/api/sessions/{id}/chat"),
            &json!({"input": "clean up"}),
        )
        .await;
    assert_ne!(
        headless["tool_calls"][0]["decision"], "allowed",
        "{headless}"
    );
    assert!(victim.exists());

    let mut stream = api
        .post(
            &format!("/api/sessions/{id}/chat/stream"),
            &json!({"input": "clean up", "interactive": true}),
        )
        .await;
    let mut buffer = String::new();
    let request = next_event(&mut stream, &mut buffer, "server_request").await;
    let request = &request["request"];
    assert_eq!(request["body"]["kind"], "tool_approval");
    assert!(victim.exists());
    let path = format!(
        "/api/sessions/{id}/requests/{}",
        request["request_id"].as_str().unwrap()
    );
    let answered = api.post_json(&path, &json!({"decision": "approve"})).await;
    assert_eq!(answered["resolution"], "approved");
    let done = next_event(&mut stream, &mut buffer, "done").await;
    assert_eq!(done["content"], "deleted it");
    assert!(!victim.exists());
    let (status, _) = api
        .send(
            reqwest::Method::POST,
            &path,
            &json!({"decision": "approve"}),
        )
        .await;
    assert_ne!(status, 200, "a grant is single-use");
}

#[tokio::test]
async fn jobs_are_created_changed_paused_and_removed() {
    let rig = Rig::new(|_| Reply::Text("unused".into())).await;
    let api = api(&rig).await;
    let job = api
        .post_json(
            "/api/jobs",
            &json!({"schedule": "every 30m", "prompt": "check the build"}),
        )
        .await;
    let id = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["prompt"], "check the build");
    assert!(job["next_run_at"].is_string());
    let (_, list) = api.get("/api/jobs").await;
    assert_eq!(list["data"].as_array().unwrap().len(), 1);
    assert_eq!(list["job_runner"], false);

    let (status, changed) = api
        .send(
            reqwest::Method::PATCH,
            &format!("/api/jobs/{id}"),
            &json!({"prompt": "check the release", "schedule": "every 2h"}),
        )
        .await;
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["id"], id.as_str());
    assert_eq!(changed["prompt"], "check the release");
    assert_eq!(changed["schedule"], "every 2h");

    let paused = api
        .post_json(&format!("/api/jobs/{id}/pause"), &json!({}))
        .await;
    assert_eq!(paused["paused"], true);
    let resumed = api
        .post_json(&format!("/api/jobs/{id}/resume"), &json!({}))
        .await;
    assert_eq!(resumed["paused"], false);

    // This server was started without a job runner.
    let (status, _) = api
        .send(
            reqwest::Method::POST,
            &format!("/api/jobs/{id}/run"),
            &json!({}),
        )
        .await;
    assert_eq!(status, 503);
    assert_eq!(
        api.send(reqwest::Method::POST, "/api/cron/fire", &json!({}))
            .await
            .0,
        503
    );
    let (status, bad) = api
        .send(
            reqwest::Method::POST,
            "/api/jobs",
            &json!({"schedule": "whenever", "prompt": "x"}),
        )
        .await;
    assert_eq!(status, 400, "{bad}");

    let (status, _) = api
        .send(
            reqwest::Method::DELETE,
            &format!("/api/jobs/{id}"),
            &json!({}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(api.get(&format!("/api/jobs/{id}")).await.0, 404);
}

#[tokio::test]
async fn cors_is_answered_only_for_configured_origins() {
    let rig = Rig::new(|_| Reply::Text("unused".into())).await;
    let api = api_with(&rig, |settings| {
        settings.cors_origins = vec!["https://app.example".into()];
    })
    .await;
    let preflight = |origin: &'static str| {
        api.client
            .request(
                reqwest::Method::OPTIONS,
                format!("{}/v1/chat/completions", api.base),
            )
            .header("Origin", origin)
            .send()
    };
    let allowed = preflight("https://app.example").await.unwrap();
    assert_eq!(allowed.status(), 204);
    assert_eq!(
        allowed.headers()["access-control-allow-origin"],
        "https://app.example"
    );
    let other = preflight("https://evil.example").await.unwrap();
    assert!(other.headers().get("access-control-allow-origin").is_none());
}

/// The overhead the API adds to a turn, with a model that answers at once.
#[tokio::test]
async fn overhead_per_request_is_measured() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let api = api(&rig).await;
    let ask = |text: String, session: Option<String>| {
        let mut request = api
            .request(reqwest::Method::POST, "/v1/chat/completions")
            .json(&json!({"messages": [{"role": "user", "content": text}]}));
        if let Some(session) = session {
            request = request.header("X-Starlings-Session-Id", session);
        }
        request.send()
    };
    let started = Instant::now();
    let first = ask("warm".into(), None).await.unwrap();
    let new_session = started.elapsed();
    let session = session_of(&first);
    let mut samples = Vec::new();
    for round in 0..20 {
        let started = Instant::now();
        let response = ask(format!("round {round}"), Some(session.clone()))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let _ = response.bytes().await.unwrap();
        samples.push(started.elapsed());
    }
    samples.sort();
    let started = Instant::now();
    let (status, _) = api.get("/v1/models").await;
    let models = started.elapsed();
    assert_eq!(status, 200);
    eprintln!(
        "api_server overhead: first request with a new session {:.1} ms; later turn p50 {:.1} ms, p95 {:.1} ms; GET /v1/models {:.2} ms",
        new_session.as_secs_f64() * 1e3,
        samples[samples.len() / 2].as_secs_f64() * 1e3,
        samples[samples.len() * 95 / 100].as_secs_f64() * 1e3,
        models.as_secs_f64() * 1e3,
    );
    assert!(samples[samples.len() / 2] < Duration::from_secs(5));
}
