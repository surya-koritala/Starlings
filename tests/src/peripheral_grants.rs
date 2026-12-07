//! Peripheral calls from a model turn (#332): a conversation client is never
//! asked to approve one, the call waits for the local operator, who sees it
//! by its opaque target identity, and the granted call then runs.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use kernel::conversation::AgentInteraction;
use kernel::resources::{ResourceBroker, ResourceProvider, ResourceType};
use kernel::tools::{ApprovalPolicy, SecurityAction, ToolBinding, ToolSecurity};
use kernel::AgentKernelImpl;
use kernel::ResourceError;
use serde_json::json;

use crate::skills::{text, tool_call, ScriptedAdapter};

const RAW_TARGET: &str = "front-door-camera-7731";

struct Camera;

#[async_trait::async_trait]
impl ResourceProvider for Camera {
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
        Ok(json!({"frame": "captured"}))
    }
}

#[tokio::test]
async fn a_model_turn_waits_for_the_local_operator_not_the_conversation_client() {
    let kernel = AgentKernelImpl::new().unwrap();
    kernel
        .resource_broker
        .register_provider(Box::new(Camera))
        .unwrap();
    kernel
        .tool_registry
        .register(ToolBinding {
            name: "capture_camera".into(),
            description: "Capture one frame from a camera".into(),
            parameters_schema: json!({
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
    let script = Arc::new(Mutex::new(VecDeque::from([
        tool_call("c1", "capture_camera", json!({"device": RAW_TARGET})),
        text("asked the operator"),
        tool_call("c2", "capture_camera", json!({"device": RAW_TARGET})),
        text("took the picture"),
    ])));
    let seen = Arc::default();
    kernel
        .register_provider(Arc::new(ScriptedAdapter {
            id: "stub".into(),
            script,
            seen: Arc::clone(&seen),
        }))
        .unwrap();
    let agent = kernel
        .create_agent_full(crate::browser_control::agent_config(
            "camera",
            "full-access",
        ))
        .await
        .unwrap()
        .id;
    // The client can answer tool approvals, and still is not asked.
    kernel.set_agent_interaction(
        agent,
        AgentInteraction {
            tool_approvals: true,
            ..AgentInteraction::default()
        },
    );

    let output = kernel.send_message(agent, "take a picture").await.unwrap();
    assert_eq!(output.content, "asked the operator");
    assert!(kernel.pending_user_question(agent).is_none());
    let result_of = |call: &str| {
        seen.lock()
            .unwrap()
            .iter()
            .flat_map(|(messages, _)| messages.clone())
            .find(|message| message.tool_call_id.as_deref() == Some(call))
            .map(|message| message.content)
            .unwrap_or_default()
    };
    let waiting = result_of("c1");
    assert!(
        waiting.contains("needs a grant from the operator"),
        "{waiting}"
    );

    let requests = kernel.peripheral_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].agent_name, "camera");
    assert!(requests[0].state.resource_identity.starts_with("sha256:"));
    assert!(!format!("{requests:?}").contains(RAW_TARGET));
    kernel
        .approve_peripheral_request(requests[0].id, ApprovalPolicy::User)
        .unwrap();

    let output = kernel.send_message(agent, "try again").await.unwrap();
    assert_eq!(output.content, "took the picture");
    assert!(result_of("c2").contains("captured"), "{}", result_of("c2"));
    assert!(kernel.peripheral_requests().is_empty());
}
