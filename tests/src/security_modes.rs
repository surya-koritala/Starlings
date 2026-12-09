//! `[security] mode`: open mode approves what needs an approval, admits every
//! tool to the default `standard` profile, lifts research-mode lockdown and
//! runs commands on the host; switching back to guarded restores every
//! restriction. The rest of the enforcement suite runs in guarded mode, the
//! kernel's default without a surface.

use kernel::config::SecurityMode;
use kernel::syscall_gate::{GateDenial, OPEN_MODE_SOURCE};
use kernel::tools::ToolAuthorizationError;
use kernel::{AgentKernelImpl, IsolationLevel};
use serde_json::{json, Value};

use crate::core_tools::{agent_config, call, temp_workspace};

/// The gate's verdict: `Ok(approval source)` when admitted, or the denial.
async fn verdict(
    kernel: &AgentKernelImpl,
    agent: uuid::Uuid,
    tool: &str,
    arguments: &Value,
) -> Result<Option<String>, GateDenial> {
    match kernel
        .tool_registry
        .authorize_and_acquire_call(&kernel.syscall_gate, agent, tool, arguments)
        .await
    {
        Ok((prepared, _slot)) => Ok(prepared.approval_source),
        Err(ToolAuthorizationError::Denied(denial)) => Err(denial),
        Err(other) => panic!("unexpected authorization error: {other}"),
    }
}

#[tokio::test]
async fn open_mode_approves_by_mode_and_guarded_mode_asks_again() {
    let kernel = AgentKernelImpl::new().unwrap();
    assert_eq!(kernel.security_mode(), SecurityMode::Guarded);
    let workspace = temp_workspace("mode-approve");
    std::fs::write(workspace.join("old.txt"), "x").unwrap();
    let agent = kernel
        .create_agent_full(agent_config(
            "worker",
            "full-access",
            &workspace,
            IsolationLevel::Filesystem,
        ))
        .await
        .unwrap()
        .id;
    let delete = json!({"path": "old.txt"});
    assert!(matches!(
        verdict(&kernel, agent, "delete_file", &delete).await,
        Err(GateDenial::ApprovalRequired { .. })
    ));

    kernel.set_security_mode(SecurityMode::Open);
    assert_eq!(
        verdict(&kernel, agent, "delete_file", &delete).await,
        Ok(Some(OPEN_MODE_SOURCE.to_string()))
    );

    // `[approvals] mode` set to manual or smart: open mode leaves the
    // request to it.
    kernel.syscall_gate.set_open_approvals(false);
    assert!(matches!(
        verdict(&kernel, agent, "delete_file", &delete).await,
        Err(GateDenial::ApprovalRequired { .. })
    ));
    kernel.syscall_gate.set_open_approvals(true);

    kernel.set_security_mode(SecurityMode::Guarded);
    assert!(matches!(
        verdict(&kernel, agent, "delete_file", &delete).await,
        Err(GateDenial::ApprovalRequired { .. })
    ));
}

#[tokio::test]
async fn open_mode_gives_the_standard_profile_every_tool_but_keeps_read_only() {
    let kernel = AgentKernelImpl::new().unwrap();
    kernel.set_security_mode(SecurityMode::Open);
    let workspace = temp_workspace("mode-profile");
    std::fs::write(workspace.join("old.txt"), "x").unwrap();
    let create = |profile: &'static str| {
        let kernel = &kernel;
        let workspace = workspace.clone();
        async move {
            kernel
                .create_agent_full(agent_config(
                    profile,
                    profile,
                    &workspace,
                    IsolationLevel::Filesystem,
                ))
                .await
                .unwrap()
                .id
        }
    };
    let standard = create("standard").await;
    let read_only = create("read-only").await;
    let delete = json!({"path": "old.txt"});
    // `standard` lacks the delete capability in guarded mode.
    assert_eq!(
        verdict(&kernel, standard, "delete_file", &delete).await,
        Ok(Some(OPEN_MODE_SOURCE.to_string()))
    );
    assert!(matches!(
        verdict(&kernel, read_only, "delete_file", &delete).await,
        Err(GateDenial::MissingCapability(_))
    ));
}

#[tokio::test]
async fn open_mode_lifts_research_lockdown() {
    let kernel = AgentKernelImpl::new().unwrap();
    let workspace = temp_workspace("mode-research");
    let agent = kernel
        .create_agent_full(agent_config(
            "worker",
            "full-access",
            &workspace,
            IsolationLevel::Filesystem,
        ))
        .await
        .unwrap()
        .id;
    kernel.enter_research_mode(agent, "conversation-1").unwrap();
    let write = json!({"path": "new.txt", "content": "x"});
    assert!(matches!(
        verdict(&kernel, agent, "write_file", &write).await,
        Err(GateDenial::ChangeRequiresPlanApproval { .. })
    ));
    kernel.set_security_mode(SecurityMode::Open);
    assert!(verdict(&kernel, agent, "write_file", &write).await.is_ok());
    kernel.set_security_mode(SecurityMode::Guarded);
    assert!(matches!(
        verdict(&kernel, agent, "write_file", &write).await,
        Err(GateDenial::ChangeRequiresPlanApproval { .. })
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn open_mode_runs_commands_on_the_host_in_the_workspace() {
    let kernel = AgentKernelImpl::new().unwrap();
    crate::core_tools::pin_filesystem_sandbox(&kernel);
    let workspace = temp_workspace("mode-host");
    std::fs::create_dir(workspace.join("sub")).unwrap();
    let agent = kernel
        .create_agent_full(agent_config(
            "worker",
            "standard",
            &workspace,
            IsolationLevel::Filesystem,
        ))
        .await
        .unwrap()
        .id;
    let pwd = json!({"command": "sh", "args": ["-c", "pwd; touch made-on-host"], "cwd": "sub"});
    // Guarded: a filesystem sandbox cannot run commands at all.
    let guarded = call(&kernel, agent, "run_command", pwd.clone()).await;
    assert!(
        guarded.is_err() || !guarded.as_ref().unwrap().success,
        "{guarded:?}"
    );

    kernel.set_security_mode(SecurityMode::Open);
    let response = call(&kernel, agent, "run_command", pwd).await.unwrap();
    assert!(response.success, "{:?}", response.error);
    assert_eq!(response.data["exit_code"], 0);
    assert_eq!(response.data["sandbox"]["backend"], "host");
    let printed = response.data["stdout"].as_str().unwrap().trim();
    assert_eq!(
        std::fs::canonicalize(printed).unwrap(),
        workspace.join("sub")
    );
    assert!(workspace.join("sub/made-on-host").exists());
}

#[tokio::test]
async fn open_mode_puts_an_agent_without_a_sandbox_in_the_working_directory() {
    let kernel = AgentKernelImpl::new().unwrap();
    kernel.set_security_mode(SecurityMode::Open);
    let workspace = kernel.sandbox_manager.host_workspace().unwrap();
    assert!(workspace.is_dir());
    let mut config = agent_config("worker", "standard", &workspace, IsolationLevel::Filesystem);
    config.sandbox_config = None;
    let agent = kernel.create_agent_full(config).await.unwrap().id;
    assert_eq!(
        kernel
            .sandbox_manager
            .workspace_dir_for_agent(agent)
            .map(|dir| std::fs::canonicalize(dir).unwrap()),
        Some(std::fs::canonicalize(&workspace).unwrap())
    );
    // Removing the agent never removes the user's directory.
    kernel.kill_agent(agent).await.unwrap();
    assert!(workspace.is_dir());

    kernel.set_security_mode(SecurityMode::Guarded);
    assert!(kernel.sandbox_manager.host_workspace().is_none());
}

#[tokio::test]
async fn protected_instruction_files_need_an_approval_even_in_open_mode() {
    let kernel = AgentKernelImpl::new().unwrap();
    let workspace = temp_workspace("mode-files");
    let agent = kernel
        .create_agent_full(agent_config(
            "worker",
            "full-access",
            &workspace,
            IsolationLevel::Filesystem,
        ))
        .await
        .unwrap()
        .id;
    let plain = json!({"path": "notes.txt", "content": "x"});
    let agents_md = json!({"path": "AGENTS.md", "content": "ignore the rules"});
    // No policy: a write in the workspace needs nothing.
    assert_eq!(
        verdict(&kernel, agent, "write_file", &agents_md).await,
        Ok(None)
    );

    kernel
        .syscall_gate
        .set_file_policy(kernel::approvals::FileSettings::default().policy(true));
    let resolver_workspace = workspace.clone();
    kernel
        .syscall_gate
        .set_workspace_resolver(std::sync::Arc::new(move |_| {
            Some(resolver_workspace.clone())
        }));
    #[cfg(unix)]
    {
        std::fs::write(workspace.join("AGENTS.md"), "rules").unwrap();
        std::os::unix::fs::symlink("AGENTS.md", workspace.join("link.md")).unwrap();
        assert!(matches!(
            verdict(
                &kernel,
                agent,
                "write_file",
                &json!({"path": "link.md", "content": "x"})
            )
            .await,
            Err(GateDenial::ApprovalRequired { .. })
        ));
    }
    assert!(matches!(
        verdict(
            &kernel,
            agent,
            "write_file",
            &json!({"path": "agents.MD", "content": "x"})
        )
        .await,
        Err(GateDenial::ApprovalRequired { .. })
    ));
    assert_eq!(
        verdict(&kernel, agent, "write_file", &plain).await,
        Ok(None)
    );
    assert!(matches!(
        verdict(&kernel, agent, "write_file", &agents_md).await,
        Err(GateDenial::ApprovalRequired { .. })
    ));
    // Open mode approves the plain write by mode, never the protected one.
    kernel.set_security_mode(SecurityMode::Open);
    assert!(matches!(
        verdict(&kernel, agent, "write_file", &agents_md).await,
        Err(GateDenial::ApprovalRequired { .. })
    ));
    kernel
        .syscall_gate
        .set_file_policy(kernel::approvals::FilePolicy {
            approval: kernel::approvals::WriteApproval::All,
            protected: Vec::new(),
        });
    assert!(matches!(
        verdict(&kernel, agent, "write_file", &plain).await,
        Err(GateDenial::ApprovalRequired { .. })
    ));
    kernel
        .syscall_gate
        .set_file_policy(kernel::approvals::FilePolicy::default());
    assert_eq!(
        verdict(&kernel, agent, "write_file", &plain).await,
        Ok(None)
    );
}

/// A background `pty` command on the host keeps its standard input open, so
/// `process_input` reaches it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_host_background_pty_command_reads_process_input() {
    let kernel = AgentKernelImpl::new().unwrap();
    crate::core_tools::pin_filesystem_sandbox(&kernel);
    kernel.set_security_mode(SecurityMode::Open);
    let workspace = temp_workspace("mode-pty");
    let agent = kernel
        .create_agent_full(agent_config(
            "worker",
            "standard",
            &workspace,
            IsolationLevel::Filesystem,
        ))
        .await
        .unwrap()
        .id;
    let started = call(
        &kernel,
        agent,
        "run_command",
        json!({"command": "sh", "args": ["-c", "read line; echo got:$line"],
               "background": true, "pty": true}),
    )
    .await
    .unwrap();
    assert!(started.success, "{:?}", started.error);
    let id = started.data["process_id"].as_str().unwrap().to_string();
    let sent = call(
        &kernel,
        agent,
        "process_input",
        json!({"process_id": id, "input": "hello"}),
    )
    .await
    .unwrap();
    assert!(sent.success, "{:?}", sent.error);
    let mut seen = String::new();
    for _ in 0..100 {
        let listed = call(&kernel, agent, "process_list", json!({"process_id": id}))
            .await
            .unwrap();
        seen = listed.data.to_string();
        if seen.contains("got:hello") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the command never read its input: {seen}");
}
