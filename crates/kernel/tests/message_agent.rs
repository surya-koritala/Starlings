//! `message_agent`: an A2A message to a registered peer goes through the
//! gate (network capability) and reaches only peers in `peers.toml`.

use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn call(
    kernel: &kernel::AgentKernelImpl,
    agent: uuid::Uuid,
    arguments: serde_json::Value,
) -> Result<serde_json::Value, String> {
    use kernel::resources::ResourceBroker;
    let (prepared, _guard) = kernel
        .tool_registry
        .authorize_and_acquire_call(&kernel.syscall_gate, agent, "message_agent", &arguments)
        .await
        .map_err(|error| error.to_string())?;
    let response = kernel
        .resource_broker
        .execute(prepared.request)
        .await
        .map_err(|error| error.to_string())?;
    if response.success {
        Ok(response.data)
    } else {
        Err(response.error.unwrap_or_default())
    }
}

fn agent(profile: &str) -> kernel::AgentConfig {
    kernel::AgentConfig {
        name: format!("messenger-{profile}"),
        task: "talk to peers".into(),
        llm_provider: "test".into(),
        permission_profile: profile.into(),
        priority: kernel::Priority::new(3).unwrap(),
        sandbox_config: None,
    }
}

#[tokio::test]
async fn a_registered_peer_answers_and_others_cannot_be_reached() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/platforms/a2a/"))
        .and(header("authorization", "Bearer lab-token"))
        .and(body_partial_json(json!({"method": "message/send",
            "params": {"message": {"parts": [{"kind": "text", "text": "status?"}]}}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"task": {"contextId": "ctx-9", "status": {"state": "TASK_STATE_COMPLETED"},
                "artifacts": [{"parts": [{"kind": "text", "text": "all green"}]}]}}})))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    // This test binary has one test, so the variable is set for it alone.
    std::env::set_var("STARLINGS_CONFIG", dir.path().join("config.toml"));
    std::fs::write(
        dir.path().join("peers.toml"),
        format!(
            "[[peer]]\nname = \"lab\"\nurl = \"{}\"\ntoken = \"lab-token\"\n",
            server.uri()
        ),
    )
    .unwrap();
    let kernel = kernel::AgentKernelImpl::new().unwrap();
    let id = kernel
        .create_agent_full(agent("standard"))
        .await
        .unwrap()
        .id;
    let answer = call(&kernel, id, json!({"peer": "lab", "message": "status?"}))
        .await
        .unwrap();
    assert_eq!(answer["reply"], "all green");
    assert_eq!(answer["context_id"], "ctx-9");
    assert_eq!(answer["trust"], "untrusted_peer_content");

    let unknown = call(&kernel, id, json!({"peer": "elsewhere", "message": "hi"}))
        .await
        .unwrap_err();
    assert!(unknown.contains("not a registered peer"), "{unknown}");

    // A profile without network access cannot message anyone.
    let reader = kernel
        .create_agent_full(agent("read-only"))
        .await
        .unwrap()
        .id;
    let refused = call(
        &kernel,
        reader,
        json!({"peer": "lab", "message": "status?"}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.to_lowercase().contains("capab") || refused.contains("denied"),
        "{refused}"
    );
}
