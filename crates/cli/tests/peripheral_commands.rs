//! `/peripheral`, the trusted local operator surface for peripheral grants
//! (#332): an operator lists a call an agent made, grants it, sees it run,
//! and revokes a grant or a use in progress, without writing Rust. The
//! device is a stub provider; the commands are the ones the interactive
//! `starlings` session runs.

use std::sync::Arc;

use kernel::resources::{ResourceBroker, ResourceProvider, ResourceType};
use kernel::tools::{ApprovalPolicy, SecurityAction, ToolBinding, ToolSecurity};
use kernel::ResourceError;
use kernel::{AgentConfig, AgentKernelImpl, Priority};
use starlings_cli::peripheral::{revoke_active, run};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const RAW_TARGET: &str = "kitchen-camera-0451";

/// A camera that captures at once, or holds the device until it is
/// cancelled.
struct StubCamera {
    hold: bool,
    started: Arc<Notify>,
}

#[async_trait::async_trait]
impl ResourceProvider for StubCamera {
    fn resource_type(&self) -> ResourceType {
        ResourceType::Peripheral
    }

    fn supported_operations(&self) -> Vec<String> {
        vec!["capture_image".into()]
    }

    async fn execute(
        &self,
        _operation: &str,
        _params: &serde_json::Value,
    ) -> Result<serde_json::Value, ResourceError> {
        Err(ResourceError::OperationFailed(
            "peripheral provider requires controlled execution".into(),
        ))
    }

    async fn execute_controlled(
        &self,
        _operation: &str,
        _params: &serde_json::Value,
        cancellation: &CancellationToken,
    ) -> Result<serde_json::Value, ResourceError> {
        self.started.notify_one();
        if self.hold {
            cancellation.cancelled().await;
            return Err(ResourceError::OperationFailed(
                "peripheral use revoked".into(),
            ));
        }
        Ok(serde_json::json!({"frame": "captured"}))
    }
}

async fn rig(hold: bool) -> (Arc<AgentKernelImpl>, kernel::AgentId, Arc<Notify>) {
    let kernel = Arc::new(AgentKernelImpl::new().unwrap());
    let started = Arc::new(Notify::new());
    kernel
        .resource_broker
        .register_provider(Box::new(StubCamera {
            hold,
            started: started.clone(),
        }))
        .unwrap();
    kernel
        .tool_registry
        .register(ToolBinding {
            name: "capture_camera".into(),
            description: "Capture one frame from a camera".into(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {"device": {"type": "string"}},
                "required": ["device"]
            }),
            resource_type: ResourceType::Peripheral,
            operation: "capture_image".into(),
            security: ToolSecurity::argument(SecurityAction::Read, "device")
                .with_approval(ApprovalPolicy::User)
                .sandboxed(),
        })
        .unwrap();
    let agent = kernel
        .create_agent_full(AgentConfig {
            name: "camera-agent".into(),
            task: "take a picture".into(),
            llm_provider: "none".into(),
            permission_profile: "full-access".into(),
            priority: Priority::default(),
            sandbox_config: None,
        })
        .await
        .unwrap()
        .id;
    (kernel, agent, started)
}

fn arguments() -> serde_json::Value {
    serde_json::json!({"device": RAW_TARGET})
}

/// The agent's call, as every caller makes it: through the gate, then the
/// broker.
async fn call(kernel: &AgentKernelImpl, agent: kernel::AgentId) -> Result<String, String> {
    let (prepared, guard) = kernel
        .tool_registry
        .authorize_and_acquire_call(&kernel.syscall_gate, agent, "capture_camera", &arguments())
        .await
        .map_err(|error| error.to_string())?;
    let response = kernel
        .resource_broker
        .execute(prepared.request)
        .await
        .map_err(|error| error.to_string())?;
    drop(guard);
    match response.error {
        Some(error) => Err(error),
        None => Ok(response.data.to_string()),
    }
}

fn request_id(listing: &str) -> u64 {
    let start = listing.find('#').expect("a request id") + 1;
    listing[start..]
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn an_operator_grants_a_listed_call_and_sees_it_run() {
    let (kernel, agent, _) = rig(false).await;
    // The agent's call waits for a grant, and the conversation answer path
    // (what a wire client's tool_approval answer reaches) cannot give one.
    let refused = call(&kernel, agent).await.unwrap_err();
    assert!(refused.contains("approval"), "{refused}");
    assert!(kernel
        .approve_tool_call(agent, "capture_camera", &arguments(), ApprovalPolicy::User)
        .is_err());

    // Without a local terminal the command shows and changes nothing.
    let piped = run(&kernel, "/peripheral", false).unwrap();
    assert!(piped.contains("needs a local terminal"), "{piped}");
    assert!(!piped.contains("capture_camera"));

    let listing = run(&kernel, "/peripheral", true).unwrap();
    assert!(listing.contains("capture_camera"), "{listing}");
    assert!(listing.contains("agent camera-agent"), "{listing}");
    assert!(listing.contains("target sha256:"), "{listing}");
    assert!(
        listing.contains("pending grants: 0  active uses: 0"),
        "{listing}"
    );
    assert!(!listing.contains(RAW_TARGET), "{listing}");
    // Asking again does not add a second request.
    call(&kernel, agent).await.unwrap_err();
    assert_eq!(run(&kernel, "/peripheral list", true).unwrap(), listing);

    let id = request_id(&listing);
    let granted = run(&kernel, &format!("/peripheral approve {id}"), true).unwrap();
    assert!(granted.contains("Granted"), "{granted}");
    assert!(!granted.contains(RAW_TARGET));
    let pending = run(&kernel, "/peripheral", true).unwrap();
    assert!(
        pending.contains("pending grants: 1  active uses: 0"),
        "{pending}"
    );

    // The agent's identical call now runs, once.
    assert_eq!(
        call(&kernel, agent).await.unwrap(),
        "{\"frame\":\"captured\"}"
    );
    assert_eq!(
        run(&kernel, "/peripheral", true).unwrap(),
        "No peripheral requests."
    );
    call(&kernel, agent).await.unwrap_err();
}

#[tokio::test]
async fn an_operator_revokes_an_unused_grant() {
    let (kernel, agent, _) = rig(false).await;
    call(&kernel, agent).await.unwrap_err();
    let id = request_id(&run(&kernel, "/peripheral", true).unwrap());
    run(&kernel, &format!("/peripheral approve {id}"), true).unwrap();
    let revoked = run(&kernel, &format!("/peripheral revoke {id}"), true).unwrap();
    assert!(
        revoked.contains("pending grant revoked: true  active uses cancelled: 0"),
        "{revoked}"
    );
    assert_eq!(
        run(&kernel, "/peripheral", true).unwrap(),
        "No peripheral requests."
    );
    // The revoked grant is gone: the call waits again.
    call(&kernel, agent).await.unwrap_err();
}

#[tokio::test]
async fn revoking_a_use_in_progress_cancels_it_and_reports_the_count() {
    let (kernel, agent, started) = rig(true).await;
    call(&kernel, agent).await.unwrap_err();
    let id = request_id(&run(&kernel, "/peripheral", true).unwrap());
    run(&kernel, &format!("/peripheral approve {id}"), true).unwrap();

    let running = {
        let kernel = kernel.clone();
        tokio::spawn(async move { call(&kernel, agent).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("the device was not used");
    let in_use = run(&kernel, "/peripheral", true).unwrap();
    assert!(
        in_use.contains("pending grants: 0  active uses: 1"),
        "{in_use}"
    );
    let indicator = starlings_cli::peripheral::in_use(&kernel);
    assert_eq!(indicator.len(), 1);
    assert!(!indicator[0].contains(RAW_TARGET));

    let revoked = run(&kernel, &format!("/peripheral revoke {id}"), true).unwrap();
    assert!(revoked.contains("active uses cancelled: 1"), "{revoked}");
    let error = tokio::time::timeout(std::time::Duration::from_secs(5), running)
        .await
        .expect("the revoked use did not end")
        .unwrap()
        .unwrap_err();
    assert!(error.contains("peripheral use revoked"), "{error}");
    assert!(revoke_active(&kernel).is_none());
}

#[tokio::test]
async fn the_interrupt_key_revokes_a_use_in_progress() {
    let (kernel, agent, started) = rig(true).await;
    call(&kernel, agent).await.unwrap_err();
    let id = request_id(&run(&kernel, "/peripheral", true).unwrap());
    run(&kernel, &format!("/peripheral approve {id}"), true).unwrap();
    let running = {
        let kernel = kernel.clone();
        tokio::spawn(async move { call(&kernel, agent).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let text = revoke_active(&kernel).expect("a use was in progress");
    assert!(text.contains("active uses cancelled: 1"), "{text}");
    assert!(!text.contains(RAW_TARGET));
    let error = running.await.unwrap().unwrap_err();
    assert!(error.contains("peripheral use revoked"), "{error}");
}

#[tokio::test]
async fn stopping_or_killing_the_agent_empties_the_operator_view() {
    for kill in [false, true] {
        let (kernel, agent, _) = rig(false).await;
        call(&kernel, agent).await.unwrap_err();
        let id = request_id(&run(&kernel, "/peripheral", true).unwrap());
        run(&kernel, &format!("/peripheral approve {id}"), true).unwrap();
        if kill {
            kernel.kill_agent(agent).await.unwrap();
        } else {
            kernel.stop_agent(agent).await.unwrap();
        }
        assert_eq!(
            run(&kernel, "/peripheral", true).unwrap(),
            "No peripheral requests.",
            "kill={kill}"
        );
        let refused = run(&kernel, &format!("/peripheral approve {id}"), true).unwrap();
        assert!(refused.contains("No peripheral request"), "{refused}");
    }
}
