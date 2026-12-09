//! The SSH run backend: commands of an agent with `isolation = "ssh"` run on
//! the allow-listed host, through the syscall gate and its approvals.
//!
//! The end-to-end case needs an SSH server; it runs when
//! `STARLINGS_TEST_SSH_PORT`, `STARLINGS_TEST_SSH_USER`,
//! `STARLINGS_TEST_SSH_KEY` and `STARLINGS_TEST_SSH_KNOWN_HOSTS` describe
//! one on 127.0.0.1 (`scripts/ssh-backend-check.sh` starts one in a
//! container) and is skipped with a printed reason otherwise.

use std::time::Instant;

use kernel::process_sandbox::{DefaultIsolation, ProcessSandboxSettings};
use kernel::resources::ResourceBroker;
use kernel::sandbox::SandboxManager;
use kernel::ssh_sandbox::SshSettings;
use kernel::syscall_gate::GateDenial;
use kernel::tools::{ApprovalPolicy, ToolAuthorizationError};
use kernel::{AgentConfig, AgentId, AgentKernelImpl, IsolationLevel, Priority};
use serde_json::{json, Value};

async fn gated(
    kernel: &AgentKernelImpl,
    agent: AgentId,
    name: &str,
    arguments: &Value,
) -> Result<Value, ToolAuthorizationError> {
    let (prepared, _slot) = kernel
        .tool_registry
        .authorize_and_acquire_call(&kernel.syscall_gate, agent, name, arguments)
        .await?;
    Ok(
        match kernel.resource_broker.execute(prepared.request).await {
            Ok(response) if response.success => response.data,
            Ok(response) => json!({"error": response.error}),
            Err(error) => json!({"error": error.to_string()}),
        },
    )
}

async fn kernel_with(ssh: SshSettings) -> (AgentKernelImpl, AgentId) {
    let kernel = AgentKernelImpl::new().unwrap();
    kernel
        .sandbox_manager
        .configure_process_sandbox(ProcessSandboxSettings {
            isolation: DefaultIsolation::Ssh,
            ssh: Some(ssh),
            ..Default::default()
        });
    let agent = kernel
        .create_agent_full(AgentConfig {
            name: "remote".into(),
            task: "run commands remotely".into(),
            llm_provider: "none".into(),
            permission_profile: "standard".into(),
            priority: Priority::default(),
            sandbox_config: None,
        })
        .await
        .unwrap()
        .id;
    (kernel, agent)
}

fn isolation(kernel: &AgentKernelImpl, agent: AgentId) -> IsolationLevel {
    let sandbox = kernel.sandbox_manager.get_sandbox_for_agent(agent).unwrap();
    kernel.sandbox_manager.isolation_level(sandbox).unwrap()
}

/// A host that is not on the allow list never becomes a command target:
/// the agent gets no remote backend and its commands are refused.
#[tokio::test]
async fn a_host_off_the_allow_list_gets_no_commands() {
    let (kernel, agent) = kernel_with(SshSettings {
        host: "unlisted.example.test".into(),
        allowed_hosts: vec!["build.example.test".into()],
        ..Default::default()
    })
    .await;
    assert_eq!(isolation(&kernel, agent), IsolationLevel::Filesystem);
    let arguments = json!({"command": "true", "args": []});
    let _ = kernel.approve_tool_call(agent, "run_command", &arguments, ApprovalPolicy::User);
    let result = gated(&kernel, agent, "run_command", &arguments).await;
    let text = format!("{result:?}");
    assert!(
        result.is_err() || text.contains("unavailable") || text.contains("error"),
        "{text}"
    );
}

fn environment() -> Option<SshSettings> {
    let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    Some(SshSettings {
        host: "127.0.0.1".into(),
        port: Some(var("STARLINGS_TEST_SSH_PORT")?.parse().ok()?),
        user: Some(var("STARLINGS_TEST_SSH_USER")?),
        identity_file: Some(var("STARLINGS_TEST_SSH_KEY")?.into()),
        known_hosts_file: Some(var("STARLINGS_TEST_SSH_KNOWN_HOSTS")?.into()),
        remote_dir: var("STARLINGS_TEST_SSH_DIR"),
        allowed_hosts: vec!["127.0.0.1".into()],
        ..Default::default()
    })
}

/// Against a real sshd: the command waits for an exact, single-use
/// approval, then runs on the remote host (it reads a file that exists only
/// there), with its exit code and output.
#[tokio::test]
async fn commands_run_on_the_remote_host_after_approval() {
    let Some(ssh) = environment() else {
        println!("skipped: STARLINGS_TEST_SSH_* do not describe an SSH server");
        return;
    };
    let (kernel, agent) = kernel_with(ssh).await;
    assert_eq!(isolation(&kernel, agent), IsolationLevel::Remote);
    let arguments = json!({"command": "cat", "args": ["/etc/starlings-remote-marker"]});
    let policy = match gated(&kernel, agent, "run_command", &arguments).await {
        Err(ToolAuthorizationError::Denied(GateDenial::ApprovalRequired { policy, .. })) => policy,
        other => panic!("a remote command needs approval: {other:?}"),
    };
    let mut timings = Vec::new();
    for round in 0..3 {
        kernel
            .approve_tool_call(agent, "run_command", &arguments, policy)
            .unwrap();
        let started = Instant::now();
        let output = gated(&kernel, agent, "run_command", &arguments)
            .await
            .unwrap();
        timings.push(started.elapsed().as_millis());
        assert_eq!(output["exit_code"], 0, "round {round}: {output}");
        assert_eq!(output["stdout"].as_str().unwrap().trim(), "remote-host");
        // Single use: the same call again needs a new approval.
        assert!(matches!(
            gated(&kernel, agent, "run_command", &arguments).await,
            Err(ToolAuthorizationError::Denied(
                GateDenial::ApprovalRequired { .. }
            ))
        ));
    }
    println!("remote command (approval to output): {timings:?} ms");

    // Arguments reach the remote program unchanged, with no shell between.
    let tricky = json!({"command": "printf", "args": ["%s|", "a b", "$(id)", "x'y"]});
    kernel
        .approve_tool_call(agent, "run_command", &tricky, policy)
        .unwrap();
    let output = gated(&kernel, agent, "run_command", &tricky).await.unwrap();
    assert_eq!(output["stdout"], "a b|$(id)|x'y|");

    // A failing command reports its exit code.
    let failing = json!({"command": "sh", "args": ["-c", "echo nope >&2; exit 3"]});
    kernel
        .approve_tool_call(agent, "run_command", &failing, policy)
        .unwrap();
    let output = gated(&kernel, agent, "run_command", &failing)
        .await
        .unwrap();
    assert_eq!(output["exit_code"], 3);
    assert_eq!(output["stderr"].as_str().unwrap().trim(), "nope");
}
