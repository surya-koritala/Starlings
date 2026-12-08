use super::*;

use crate::agent_struct::CapabilitySet;
use crate::syscall_gate::{GateDenial, GateStats};
use crate::tools::{SecurityAction, ToolSecurity};

fn config(name: &str) -> AgentConfig {
    AgentConfig {
        name: name.into(),
        task: "counter fixture".into(),
        llm_provider: "stub".into(),
        permission_profile: "standard".into(),
        priority: Priority::default(),
        sandbox_config: None,
    }
}

async fn reader(kernel: &AgentKernelImpl, tenant: &str) -> Principal {
    let user_id = kernel
        .register_user(tenant, "reader", "reader@counter.invalid", Role::ReadOnly)
        .await
        .unwrap();
    Principal {
        user_id,
        tenant_id: tenant.to_string(),
        role: Role::ReadOnly,
        credential: None,
    }
}

async fn counters(kernel: &AgentKernelImpl, principal: &Principal, id: uuid::Uuid) -> GateStats {
    let call = Syscall::AgentInfo {
        agent_id: id.to_string(),
    };
    match dispatch_scoped(kernel, call, Some(principal)).await {
        SyscallReply::AgentInfo { gate_decisions, .. } => gate_decisions,
        other => panic!("expected owned agent counters, got {other:?}"),
    }
}

#[derive(Clone, Copy)]
enum DenialClass {
    Declaration,
    Namespace,
    Capability,
    Mac,
    Approval,
    Cgroup,
}

/// Deny one tool call of `class`, then read the agent's counters with a
/// tenant read-only principal over `AgentInfo`.
async fn assert_denial_exposed(class: DenialClass) {
    let mut settings = crate::config::Config::default();
    settings.budgets.max_concurrent_tool_calls = 1;
    let context = Arc::new(crate::context::SqliteContextManager::in_memory().unwrap());
    let kernel = AgentKernelImpl::with_context_manager(
        context,
        &settings.budgets,
        settings.mac_enforcing,
        &settings.mac_rules,
    )
    .unwrap();
    let tenant = kernel.create_tenant("counter-owner").await.unwrap();
    let principal = reader(&kernel, &tenant).await;
    let agent = kernel
        .create_agent_for_tenant(&tenant, config("owned-counter"))
        .await
        .unwrap();
    let gate = &kernel.syscall_gate;
    gate.set_capabilities(agent.id, CapabilitySet::all());
    assert_eq!(
        counters(&kernel, &principal, agent.id).await,
        GateStats::default()
    );

    let mut expected = GateStats::default();
    let mut slot = None;
    let call = match class {
        DenialClass::Declaration => {
            expected.denied_unknown = 1;
            Some(("absent-counter-tool", serde_json::json!({})))
        }
        DenialClass::Namespace => {
            // The gate's own namespace verdict, seen by a caller that holds
            // the declaration. A hidden name looked up through the registry
            // counts as unknown instead (see the test below).
            gate.register_tool_namespace("read_file", u64::MAX);
            let security = ToolSecurity::constant(SecurityAction::Read, "counter:declared");
            let verdict = gate
                .check_tool_call_declared(agent.id, "read_file", "counter:declared", 0, &security)
                .await;
            assert!(matches!(verdict, Err(GateDenial::NotInNamespace { .. })));
            expected.denied_namespace = 1;
            None
        }
        DenialClass::Capability => {
            gate.set_capabilities(agent.id, CapabilitySet::none());
            expected.denied_capability = 1;
            Some((
                "http_get",
                serde_json::json!({"url": "https://counter.invalid/never-requested"}),
            ))
        }
        DenialClass::Mac => {
            gate.load_mac_policy(vec![crate::mac::PolicyRule {
                subject: "*".into(),
                action: "*".into(),
                object: "*".into(),
                decision: "deny".into(),
            }])
            .await;
            gate.set_mac_enforcing(true).await;
            expected.denied_mac = 1;
            Some((
                "read_file",
                serde_json::json!({"path": "counter-unread.txt"}),
            ))
        }
        DenialClass::Approval => {
            // Contained commands not approved by policy: this one needs a
            // person, whatever this host's sandbox runs.
            kernel.sandbox_manager.configure_process_sandbox(
                crate::process_sandbox::ProcessSandboxSettings {
                    contained_commands: crate::process_sandbox::ContainedCommands {
                        approve: false,
                        workspaces: Vec::new(),
                    },
                    ..kernel.sandbox_manager.process_settings()
                },
            );
            expected.denied_approval = 1;
            Some((
                "run_command",
                serde_json::json!({"command": "counter-never-executed", "args": []}),
            ))
        }
        DenialClass::Cgroup => {
            // Hold the agent's only concurrent tool slot.
            slot = Some(gate.acquire_tool_call(agent.id).unwrap());
            expected.denied_cgroup = 1;
            Some((
                "read_file",
                serde_json::json!({"path": "counter-unread.txt"}),
            ))
        }
    };
    if let Some((tool, args)) = call {
        let reply = dispatch(
            &kernel,
            Syscall::CallTool {
                agent_id: agent.id.to_string(),
                tool: tool.into(),
                args,
            },
        )
        .await;
        assert!(
            matches!(
                reply,
                SyscallReply::TypedError { .. } | SyscallReply::Error { .. }
            ),
            "the call must be denied: {reply:?}"
        );
    }
    assert_eq!(counters(&kernel, &principal, agent.id).await, expected);
    assert_eq!(
        counters(&kernel, &principal, agent.id).await,
        expected,
        "reading the counters is not itself a gate decision"
    );
    assert_eq!(gate.stats(), expected, "one verdict, counted once");
    drop(slot);
}

#[tokio::test]
async fn declaration_denial_is_exposed_per_agent() {
    assert_denial_exposed(DenialClass::Declaration).await;
}

#[tokio::test]
async fn namespace_denial_is_exposed_per_agent() {
    assert_denial_exposed(DenialClass::Namespace).await;
}

#[tokio::test]
async fn capability_denial_is_exposed_per_agent() {
    assert_denial_exposed(DenialClass::Capability).await;
}

#[tokio::test]
async fn mac_denial_is_exposed_per_agent() {
    assert_denial_exposed(DenialClass::Mac).await;
}

#[tokio::test]
async fn approval_denial_is_exposed_per_agent() {
    assert_denial_exposed(DenialClass::Approval).await;
}

#[tokio::test]
async fn cgroup_denial_is_exposed_per_agent() {
    assert_denial_exposed(DenialClass::Cgroup).await;
}

#[tokio::test]
async fn hidden_and_absent_tools_have_the_same_error_and_counter_delta() {
    let kernel = AgentKernelImpl::new().unwrap();
    let tenant = kernel.create_tenant("counter-oracle").await.unwrap();
    let principal = reader(&kernel, &tenant).await;
    let agent = kernel
        .create_agent_for_tenant(&tenant, config("counter-oracle"))
        .await
        .unwrap();
    kernel
        .syscall_gate
        .register_tool_namespace("read_file", u64::MAX);
    let call = |tool: &str| Syscall::CallTool {
        agent_id: agent.id.to_string(),
        tool: tool.into(),
        args: serde_json::json!({"path": "never-read"}),
    };
    let hidden = dispatch(&kernel, call("read_file")).await;
    let after_hidden = counters(&kernel, &principal, agent.id).await;
    let absent = dispatch(&kernel, call("absent-counter-tool")).await;
    let after_absent = counters(&kernel, &principal, agent.id).await;
    assert_eq!(
        serde_json::to_value(hidden).unwrap(),
        serde_json::to_value(absent).unwrap()
    );
    assert_eq!(after_hidden.denied_unknown, 1);
    assert_eq!(after_absent.denied_unknown, 2);
    assert_eq!(after_absent.denied_namespace, 0);
}

#[tokio::test]
async fn tenant_reads_its_own_agent_counters_but_not_another_tenants() {
    let kernel = AgentKernelImpl::new().unwrap();
    let tenant_a = kernel.create_tenant("counter-a").await.unwrap();
    let tenant_b = kernel.create_tenant("counter-b").await.unwrap();
    let principal = reader(&kernel, &tenant_a).await;
    let own = kernel
        .create_agent_for_tenant(&tenant_a, config("own"))
        .await
        .unwrap();
    let foreign = kernel
        .create_agent_for_tenant(&tenant_b, config("foreign"))
        .await
        .unwrap();
    for id in [own.id, foreign.id] {
        dispatch(
            &kernel,
            Syscall::CallTool {
                agent_id: id.to_string(),
                tool: "absent-counter-tool".into(),
                args: serde_json::json!({}),
            },
        )
        .await;
    }
    assert_eq!(
        counters(&kernel, &principal, own.id).await.denied_unknown,
        1
    );
    for id in [foreign.id, uuid::Uuid::new_v4()] {
        let reply = dispatch_scoped(
            &kernel,
            Syscall::AgentInfo {
                agent_id: id.to_string(),
            },
            Some(&principal),
        )
        .await;
        assert!(authorization_denied(&reply), "got {reply:?}");
        assert!(!serde_json::to_string(&reply)
            .unwrap()
            .contains("gate_decisions"));
    }
    // The process-wide view stays system-only.
    assert!(authorization_denied(
        &dispatch_scoped(&kernel, Syscall::GateStats, Some(&principal)).await
    ));
}

/// The in-process reply is the prose error a v2 connection sends as the
/// typed `AuthorizationDenied`.
fn authorization_denied(reply: &SyscallReply) -> bool {
    match reply {
        SyscallReply::Error { message } => {
            WireErrorCode::classify(message).0 == WireErrorCode::AuthorizationDenied
        }
        SyscallReply::TypedError { code, .. } => *code == WireErrorCode::AuthorizationDenied,
        _ => false,
    }
}

#[tokio::test]
async fn agent_counters_reset_on_kernel_restart() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("starlings.db");
    let id = {
        let kernel = AgentKernelImpl::with_db_path(&database).unwrap();
        let agent = kernel.create_agent_full(config("restart")).await.unwrap();
        dispatch(
            &kernel,
            Syscall::CallTool {
                agent_id: agent.id.to_string(),
                tool: "absent-counter-tool".into(),
                args: serde_json::json!({}),
            },
        )
        .await;
        assert_eq!(kernel.syscall_gate.agent_stats(agent.id).denied_unknown, 1);
        agent.id
    };
    let restored = AgentKernelImpl::with_db_path(&database).unwrap();
    match dispatch(
        &restored,
        Syscall::AgentInfo {
            agent_id: id.to_string(),
        },
    )
    .await
    {
        SyscallReply::AgentInfo { gate_decisions, .. } => {
            assert_eq!(gate_decisions, GateStats::default())
        }
        other => panic!("a restored agent should have fresh counters: {other:?}"),
    }
}
