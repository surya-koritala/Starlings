//! The MCP client against a real stdio server (`starlings-mcp-fake-server`)
//! started in the native process sandbox (bubblewrap on Linux, Seatbelt on
//! macOS, an AppContainer on Windows), through the kernel's gate and
//! resource broker; HTTP servers and OAuth against local mock servers.
//!
//! The isolated tests need the platform's sandbox. Where it is missing they
//! print an explicit `SKIP` line and return, as the process sandbox tests
//! do, unless `STARLINGS_REQUIRE_NATIVE_SANDBOX` is set (the native
//! qualification job), which turns that into a failure.

use kernel::mcp::{McpConfig, McpServerConfig, McpTransport, UNTRUSTED_MCP_CONTENT};
use kernel::process_sandbox::ProcessSandboxSettings;
use kernel::resources::ResourceBroker;
use kernel::syscall_gate::GateDenial;
use kernel::tools::{ApprovalPolicy, ToolAuthorizationError};
use kernel::{AgentConfig, AgentId, AgentKernelImpl, Priority};
use serde_json::{json, Value};

const FAKE: &str = env!("CARGO_BIN_EXE_starlings-mcp-fake-server");

fn server(trust_hints: bool) -> McpServerConfig {
    McpServerConfig {
        name: "fake".into(),
        transport: McpTransport::Stdio,
        command: Some(FAKE.into()),
        env: vec!["STARLINGS_FAKE_MCP_VISIBLE".into()],
        approval: ApprovalPolicy::User,
        trust_read_only_hints: trust_hints,
        ..Default::default()
    }
}

fn kernel_with(server: McpServerConfig, max_restarts: u32) -> AgentKernelImpl {
    let kernel = AgentKernelImpl::new().unwrap();
    kernel
        .configure_mcp(McpConfig {
            max_restarts,
            call_timeout_secs: 20,
            servers: vec![server],
            ..Default::default()
        })
        .unwrap();
    kernel
}

async fn agent(kernel: &AgentKernelImpl, profile: &str) -> AgentId {
    kernel
        .create_agent_full(AgentConfig {
            name: format!("mcp-{profile}"),
            task: "use MCP tools".into(),
            llm_provider: "test".into(),
            permission_profile: profile.into(),
            priority: Priority::default(),
            sandbox_config: None,
        })
        .await
        .unwrap()
        .id
}

/// Gate admission, then the broker, exactly as an agent turn executes a call.
async fn call(
    kernel: &AgentKernelImpl,
    agent: AgentId,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    let (prepared, _slot) = kernel
        .tool_registry
        .authorize_and_acquire_call(&kernel.syscall_gate, agent, tool, &arguments)
        .await
        .map_err(|error| format!("gate: {error:?}"))?;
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

async fn approved_call(
    kernel: &AgentKernelImpl,
    agent: AgentId,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    kernel
        .approve_tool_call(agent, tool, &arguments, ApprovalPolicy::User)
        .unwrap();
    call(kernel, agent, tool, arguments).await
}

/// Whether this platform's process sandbox can run here.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn backend(test: &str) -> bool {
    match kernel::process_sandbox::availability(&ProcessSandboxSettings::default()) {
        Ok(_) => true,
        Err(reason) if std::env::var_os("STARLINGS_REQUIRE_NATIVE_SANDBOX").is_some() => {
            panic!("{test}: the native process sandbox is required here: {reason}")
        }
        Err(reason) => {
            println!("SKIP {test}: {reason}");
            false
        }
    }
}

#[cfg(not(windows))]
#[tokio::test]
async fn without_an_isolation_backend_no_server_starts() {
    let kernel = kernel_with(server(false), 3);
    kernel
        .sandbox_manager
        .configure_process_sandbox(ProcessSandboxSettings {
            bwrap_path: Some("/nonexistent/starlings/bwrap".into()),
            supervisor_path: Some("/nonexistent/starlings/starlings-sandbox-supervisor".into()),
            ..Default::default()
        });
    let status = kernel.connect_mcp_servers().await;
    assert!(!status[0].running);
    assert!(status[0].tools.is_empty());
    let error = status[0].last_error.clone().unwrap();
    assert!(
        error.contains("bwrap")
            || error.contains("bubblewrap")
            || error.contains("starlings-sandbox-supervisor")
            || error.contains("native process sandbox"),
        "unexpected reason: {error}"
    );
    assert!(!kernel.tool_registry.has_tool("mcp__fake__echo"));
    // With no tool registered, a call is refused at the gate's declaration
    // stage; nothing is started on the host.
    let agent = agent(&kernel, "standard").await;
    let error = call(&kernel, agent, "mcp__fake__echo", json!({"text": "x"}))
        .await
        .unwrap_err();
    assert!(error.contains("gate"), "{error}");
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[tokio::test]
async fn an_isolated_server_is_listed_gated_called_and_marked_untrusted() {
    if !backend("an_isolated_server_is_listed_gated_called_and_marked_untrusted") {
        return;
    }
    std::env::set_var("STARLINGS_FAKE_MCP_VISIBLE", "passed-through");
    std::env::set_var("STARLINGS_FAKE_MCP_HIDDEN", "kernel-only");
    let kernel = kernel_with(server(true), 3);
    let status = kernel.connect_mcp_servers().await;
    assert!(status[0].running, "{status:?}");
    for tool in [
        "echo",
        "write_note",
        "probe",
        "add_tool",
        "crash",
        "list_resources",
        "read_resource",
        "list_prompts",
        "get_prompt",
    ] {
        assert!(
            status[0].tools.contains(&format!("mcp__fake__{tool}")),
            "{status:?}"
        );
    }
    let standard = agent(&kernel, "standard").await;
    let read_only = agent(&kernel, "read-only").await;

    // A trusted read-only hint, and the protocol's resource and prompt
    // reads: no approval, and open to read-only agents.
    for caller in [standard, read_only] {
        let echoed = call(&kernel, caller, "mcp__fake__echo", json!({"text": "hi"}))
            .await
            .unwrap();
        assert_eq!(echoed["content"], "hi");
        assert_eq!(echoed["trust"], UNTRUSTED_MCP_CONTENT);
        let read = call(
            &kernel,
            caller,
            "mcp__fake__read_resource",
            json!({"uri": "note://readme"}),
        )
        .await
        .unwrap();
        assert!(read["content"].as_str().unwrap().starts_with("Notes live"));
        assert_eq!(read["trust"], UNTRUSTED_MCP_CONTENT);
        let prompt = call(
            &kernel,
            caller,
            "mcp__fake__get_prompt",
            json!({"name": "review", "arguments": {"file": "main.rs"}}),
        )
        .await
        .unwrap();
        assert_eq!(prompt["messages"][0]["text"], "Review main.rs.");
    }

    // Everything else needs CAP_EXEC and an exact approval.
    let probe = call(&kernel, read_only, "mcp__fake__probe", json!({})).await;
    assert!(
        probe.as_ref().unwrap_err().contains("MissingCapability"),
        "{probe:?}"
    );
    let unapproved = kernel
        .tool_registry
        .authorize_and_acquire_call(
            &kernel.syscall_gate,
            standard,
            "mcp__fake__probe",
            &json!({}),
        )
        .await;
    assert!(matches!(
        unapproved,
        Err(ToolAuthorizationError::Denied(
            GateDenial::ApprovalRequired { .. }
        ))
    ));

    // The server sees its own directory, not the host: the repository the
    // server binary was built in is not visible.
    let host_file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let probe = approved_call(
        &kernel,
        standard,
        "mcp__fake__probe",
        json!({"path": host_file}),
    )
    .await
    .unwrap();
    assert_eq!(probe["trust"], UNTRUSTED_MCP_CONTENT);
    let report: Value = serde_json::from_str(probe["content"].as_str().unwrap()).unwrap();
    if cfg!(target_os = "linux") {
        assert_eq!(report["cwd"], "/workspace");
    } else {
        let cwd = report["cwd"].as_str().unwrap();
        assert!(cwd.ends_with("fake"), "{cwd}");
    }
    assert_eq!(report["etc_passwd_readable"], false);
    assert_eq!(report["path_visible"], false);
    assert_eq!(report["root_visible"], false);
    assert_eq!(report["allowed_variable"], "passed-through");
    assert_eq!(report["other_variable"], Value::Null);

    let note = json!({"name": "note.txt", "text": "kept"});
    let written = approved_call(&kernel, standard, "mcp__fake__write_note", note)
        .await
        .unwrap();
    assert_eq!(written["content"], "stored 4 bytes");
    assert_eq!(written["is_error"], false);

    // A changed tool list is picked up on the next call.
    approved_call(&kernel, standard, "mcp__fake__add_tool", json!({}))
        .await
        .unwrap();
    call(
        &kernel,
        standard,
        "mcp__fake__echo",
        json!({"text": "again"}),
    )
    .await
    .unwrap();
    assert!(kernel.tool_registry.has_tool("mcp__fake__late"));

    kernel.shutdown().await.unwrap();
    assert!(!kernel.tool_registry.has_tool("mcp__fake__echo"));
}

/// Resources and prompts of a server whose read-only claims are not
/// trusted need its approval like its other tools; trusting it lifts that.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[tokio::test]
async fn resource_and_prompt_access_needs_the_servers_approval_unless_trusted() {
    if !backend("resource_and_prompt_access_needs_the_servers_approval_unless_trusted") {
        return;
    }
    let kernel = kernel_with(server(false), 0);
    assert!(kernel.connect_mcp_servers().await[0].running);
    let standard = agent(&kernel, "standard").await;
    let read_only = agent(&kernel, "read-only").await;
    for (tool, arguments) in [
        ("mcp__fake__read_resource", json!({"uri": "note://readme"})),
        (
            "mcp__fake__get_prompt",
            json!({"name": "review", "arguments": {"file": "a"}}),
        ),
        ("mcp__fake__list_resources", json!({})),
    ] {
        assert_eq!(
            kernel.tool_registry.is_read_only(tool),
            Some(false),
            "{tool}"
        );
        let unapproved = kernel
            .tool_registry
            .authorize_and_acquire_call(&kernel.syscall_gate, standard, tool, &arguments)
            .await;
        assert!(
            matches!(
                unapproved,
                Err(ToolAuthorizationError::Denied(
                    GateDenial::ApprovalRequired { .. }
                ))
            ),
            "{tool}"
        );
        let denied = call(&kernel, read_only, tool, arguments.clone())
            .await
            .unwrap_err();
        assert!(denied.contains("MissingCapability"), "{tool}: {denied}");
        let approved = approved_call(&kernel, standard, tool, arguments)
            .await
            .unwrap();
        assert_eq!(approved["trust"], UNTRUSTED_MCP_CONTENT);
    }
    kernel.shutdown().await.unwrap();

    let trusted = kernel_with(server(true), 0);
    trusted.connect_mcp_servers().await;
    assert_eq!(
        trusted
            .tool_registry
            .is_read_only("mcp__fake__read_resource"),
        Some(true)
    );
    trusted.shutdown().await.unwrap();
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[tokio::test]
async fn a_crashing_server_is_restarted_up_to_its_bound() {
    if !backend("a_crashing_server_is_restarted_up_to_its_bound") {
        return;
    }
    let kernel = kernel_with(server(true), 1);
    assert!(kernel.connect_mcp_servers().await[0].running);
    let standard = agent(&kernel, "standard").await;
    let error = approved_call(&kernel, standard, "mcp__fake__crash", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("not retried"), "{error}");
    // One restart is allowed.
    call(
        &kernel,
        standard,
        "mcp__fake__echo",
        json!({"text": "back"}),
    )
    .await
    .unwrap();
    assert_eq!(kernel.mcp().status().await[0].restarts, 1);
    approved_call(&kernel, standard, "mcp__fake__crash", json!({}))
        .await
        .unwrap_err();
    let error = call(&kernel, standard, "mcp__fake__echo", json!({"text": "x"}))
        .await
        .unwrap_err();
    assert!(error.contains("restart limit"), "{error}");
}

/// A server reaches the network only through its egress proxy, and only the
/// hosts and ports it lists; without `allowed_hosts` it has none at all.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_server_reaches_only_its_allowed_hosts_through_the_proxy() {
    if !backend("a_server_reaches_only_its_allowed_hosts_through_the_proxy") {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            use std::io::Write;
            let _ = (&stream).write_all(b"HTTP/1.0 200 OK\r\n\r\nhello");
        }
    });
    let target = format!("127.0.0.1:{port}");

    let closed = kernel_with(server(true), 0);
    closed.connect_mcp_servers().await;
    let standard = agent(&closed, "standard").await;
    let result = approved_call(
        &closed,
        standard,
        "mcp__fake__net",
        json!({"target": target}),
    )
    .await
    .unwrap();
    let seen: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
    assert_eq!(seen, json!({"direct": false, "proxy": null}));
    closed.shutdown().await.unwrap();

    let mut networked = server(true);
    networked.allowed_hosts = vec!["127.0.0.1".into()];
    networked.allowed_ports = vec![port];
    let open = kernel_with(networked, 0);
    let status = open.connect_mcp_servers().await;
    if status[0]
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("forwarder"))
    {
        println!("SKIP a_server_reaches_only_its_allowed_hosts_through_the_proxy: {status:?}");
        return;
    }
    assert!(status[0].running, "{status:?}");
    let standard = agent(&open, "standard").await;
    for (asked, expected) in [
        (target.clone(), json!({"direct": false, "proxy": "200"})),
        (
            "127.0.0.2:443".to_string(),
            json!({"direct": false, "proxy": "403"}),
        ),
    ] {
        let result = approved_call(&open, standard, "mcp__fake__net", json!({"target": asked}))
            .await
            .unwrap();
        let seen: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
        assert_eq!(seen, expected, "{asked}");
    }
    open.shutdown().await.unwrap();
}

/// Windows has no egress proxy for a stdio server: one that asks for
/// network is refused with the reason, never started with full network.
#[cfg(windows)]
#[tokio::test]
async fn a_networked_stdio_server_is_refused_on_windows() {
    let mut networked = server(true);
    networked.allowed_hosts = vec!["example.com".into()];
    let kernel = kernel_with(networked, 0);
    let status = kernel.connect_mcp_servers().await;
    assert!(!status[0].running);
    assert!(
        status[0]
            .last_error
            .as_deref()
            .unwrap()
            .contains("allowed_hosts"),
        "{status:?}"
    );
}

/// One plain host process speaking to the fake server: the start time
/// without any sandbox (spawn, `initialize`, `tools/list`), as a baseline.
fn unsandboxed_start_ms() -> f64 {
    use std::io::{BufRead, Write};
    let began = std::time::Instant::now();
    let mut child = std::process::Command::new(FAKE)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    for request in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
    ] {
        writeln!(input, "{request}").unwrap();
        if request.contains("\"id\"") {
            line.clear();
            output.read_line(&mut line).unwrap();
        }
    }
    let elapsed = began.elapsed().as_secs_f64() * 1000.0;
    drop(input);
    let _ = child.wait();
    elapsed
}

/// Start time and per-call overhead, printed for the report: the server
/// started bare and in the sandbox; `ping` on the open connection (the
/// transport alone); the gate's authorization alone; and `echo` through the
/// whole gate and broker path. Not a pass/fail check.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[tokio::test]
async fn overhead_numbers() {
    if !backend("overhead_numbers") {
        return;
    }
    let median = |mut values: Vec<f64>| {
        values.sort_by(|a, b| a.partial_cmp(b).unwrap());
        values[values.len() / 2]
    };
    let bare: Vec<f64> = (0..5).map(|_| unsandboxed_start_ms()).collect();
    let mut sandboxed = Vec::new();
    for _ in 0..5 {
        let kernel = kernel_with(server(true), 0);
        let began = std::time::Instant::now();
        let status = kernel.connect_mcp_servers().await;
        assert!(status[0].running, "{status:?}");
        sandboxed.push(began.elapsed().as_secs_f64() * 1000.0);
        kernel.shutdown().await.unwrap();
    }
    let kernel = kernel_with(server(true), 0);
    kernel.connect_mcp_servers().await;
    let caller = agent(&kernel, "standard").await;
    let (mut gate, mut gated, mut pings) = (Vec::new(), Vec::new(), Vec::new());
    for round in 0..200 {
        let arguments = json!({"text": round.to_string()});
        let began = std::time::Instant::now();
        let admitted = kernel
            .tool_registry
            .authorize_and_acquire_call(&kernel.syscall_gate, caller, "mcp__fake__echo", &arguments)
            .await
            .unwrap();
        gate.push(began.elapsed().as_secs_f64() * 1000.0);
        drop(admitted);
        let began = std::time::Instant::now();
        call(&kernel, caller, "mcp__fake__echo", arguments)
            .await
            .unwrap();
        gated.push(began.elapsed().as_secs_f64() * 1000.0);
        pings.push(kernel.mcp().ping("fake").await.unwrap());
    }
    // Boot with the tool list cached by an earlier boot on the same data
    // directory: the tools are registered without starting the server, and
    // the first call starts it.
    let directory =
        std::env::temp_dir().join(format!("starlings-mcp-boot-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let database = directory.join("starlings.db");
    let boot = |database: &std::path::Path| {
        let kernel = AgentKernelImpl::with_db_path(database).unwrap();
        kernel
            .configure_mcp(McpConfig {
                servers: vec![server(true)],
                ..Default::default()
            })
            .unwrap();
        kernel
    };
    let first = boot(&database);
    first.connect_mcp_servers().await;
    first.shutdown().await.unwrap();
    drop(first);
    let (mut cached_boot, mut first_call) = (Vec::new(), Vec::new());
    for _ in 0..5 {
        let kernel = boot(&database);
        let began = std::time::Instant::now();
        let status = kernel.connect_mcp_servers().await;
        cached_boot.push(began.elapsed().as_secs_f64() * 1000.0);
        assert!(status[0].on_demand && !status[0].running, "{status:?}");
        let caller = agent(&kernel, "standard").await;
        let began = std::time::Instant::now();
        call(&kernel, caller, "mcp__fake__echo", json!({"text": "first"}))
            .await
            .unwrap();
        first_call.push(began.elapsed().as_secs_f64() * 1000.0);
        kernel.shutdown().await.unwrap();
        drop(kernel);
    }
    let _ = std::fs::remove_dir_all(&directory);
    println!(
        "MCP_NUMBERS {}",
        json!({
            "platform": std::env::consts::OS,
            "start_bare_ms": median(bare),
            "start_sandboxed_ms": median(sandboxed),
            "boot_with_cache_ms": median(cached_boot),
            "first_call_after_cached_boot_ms": median(first_call),
            "ping_ms": median(pings),
            "gate_authorize_ms": median(gate),
            "echo_through_gate_ms": median(gated),
        })
    );
    kernel.shutdown().await.unwrap();
}

mod http {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const TOKEN_VARIABLE: &str = "STARLINGS_TEST_MCP_HTTP_TOKEN";
    const TOKEN: &str = "test-token-not-a-secret";

    fn remote(url: String, port: u16) -> McpServerConfig {
        McpServerConfig {
            name: "remote".into(),
            transport: McpTransport::Http,
            command: None,
            env: Vec::new(),
            url: Some(url),
            bearer_token_env: Some(TOKEN_VARIABLE.into()),
            allowed_hosts: vec!["127.0.0.1".into()],
            allowed_ports: vec![port],
            ..server(false)
        }
    }

    async fn mock_server() -> MockServer {
        let mock = MockServer::start().await;
        let bearer = format!("Bearer {TOKEN}");
        Mock::given(method("POST"))
            .and(header("authorization", bearer.as_str()))
            .and(body_partial_json(json!({"method": "initialize"})))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Mcp-Session-Id", "session-1")
                    .set_body_json(json!({"jsonrpc": "2.0", "id": 1, "result": {
                        "protocolVersion": "2025-06-18",
                        "serverInfo": {"name": "remote", "version": "1"}}})),
            )
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(header("mcp-session-id", "session-1"))
            .and(body_partial_json(
                json!({"method": "notifications/initialized"}),
            ))
            .respond_with(ResponseTemplate::new(202))
            .mount(&mock)
            .await;
        let list = json!({"jsonrpc": "2.0", "id": 2, "result": {"tools": [
            {"name": "lookup", "description": "Look a word up",
             "inputSchema": {"type": "object", "properties": {"word": {"type": "string"}}},
             "annotations": {"readOnlyHint": true}}]}});
        Mock::given(method("POST"))
            .and(header("mcp-session-id", "session-1"))
            .and(body_partial_json(json!({"method": "tools/list"})))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!("event: message\ndata: {list}\n\n"),
                "text/event-stream",
            ))
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(header("mcp-session-id", "session-1"))
            .and(header("mcp-protocol-version", "2025-06-18"))
            .and(body_partial_json(json!({"method": "tools/call",
                "params": {"name": "lookup", "arguments": {"word": "kernel"}}})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": 3, "result": {
                    "content": [{"type": "text", "text": "the core of an OS"}]}})))
            .mount(&mock)
            .await;
        mock
    }

    #[tokio::test]
    async fn a_remote_server_is_reached_through_its_allow_list_and_gated() {
        std::env::set_var(TOKEN_VARIABLE, TOKEN);
        let mock = mock_server().await;
        let port = mock.address().port();
        let kernel = AgentKernelImpl::new().unwrap();
        kernel
            .configure_mcp(McpConfig {
                servers: vec![remote(format!("{}/mcp", mock.uri()), port)],
                ..Default::default()
            })
            .unwrap();
        let status = kernel.connect_mcp_servers().await;
        assert_eq!(status[0].tools, ["mcp__remote__lookup"], "{status:?}");
        assert!(!format!("{status:?}").contains(TOKEN));

        // The hint is not trusted: the call is a network action, which the
        // default policy denies to read-only agents, and needs approval.
        let read_only = agent(&kernel, "read-only").await;
        let denied = call(
            &kernel,
            read_only,
            "mcp__remote__lookup",
            json!({"word": "kernel"}),
        )
        .await
        .unwrap_err();
        assert!(
            denied.contains("MacDeny") || denied.contains("MissingCapability"),
            "{denied}"
        );
        let standard = agent(&kernel, "standard").await;
        let arguments = json!({"word": "kernel"});
        assert!(matches!(
            kernel
                .tool_registry
                .authorize_and_acquire_call(
                    &kernel.syscall_gate,
                    standard,
                    "mcp__remote__lookup",
                    &arguments
                )
                .await,
            Err(ToolAuthorizationError::Denied(
                GateDenial::ApprovalRequired { .. }
            ))
        ));
        let result = approved_call(&kernel, standard, "mcp__remote__lookup", arguments)
            .await
            .unwrap();
        assert_eq!(result["content"], "the core of an OS");
        assert_eq!(result["trust"], UNTRUSTED_MCP_CONTENT);
        assert!(!result.to_string().contains(TOKEN));
    }

    #[tokio::test]
    async fn a_remote_server_outside_its_allow_list_is_not_contacted() {
        std::env::set_var(TOKEN_VARIABLE, TOKEN);
        let mock = MockServer::start().await;
        let port = mock.address().port();
        let kernel = AgentKernelImpl::new().unwrap();
        let mut config = remote(format!("{}/mcp", mock.uri()), port);
        config.allowed_hosts = vec!["mcp.example.com".into()];
        kernel
            .configure_mcp(McpConfig {
                servers: vec![config],
                ..Default::default()
            })
            .unwrap();
        let status = kernel.connect_mcp_servers().await;
        assert!(status[0].tools.is_empty());
        assert!(
            status[0]
                .last_error
                .as_deref()
                .unwrap()
                .contains("egress policy"),
            "{status:?}"
        );
        assert!(mock.received_requests().await.unwrap().is_empty());
    }
}

/// OAuth sign-in and refresh against a local mock authorization server: the
/// MCP server and the authorization server are separate listeners, as in
/// production.
mod oauth {
    use super::*;
    use base64::Engine;
    use kernel::mcp::oauth::{start_login, LoginError, TokenSet};
    use kernel::mcp::McpOAuthConfig;
    use wiremock::matchers::{body_string_contains, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn query(url: &str) -> std::collections::HashMap<String, String> {
        reqwest::Url::parse(url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }

    /// An MCP server that wants `Bearer access-2` and refuses anything else
    /// with a 401 naming its protected resource metadata.
    async fn protected_mcp(authorization: &MockServer) -> MockServer {
        let mcp = MockServer::start().await;
        let authorized = || header("authorization", "Bearer access-2");
        Mock::given(method("POST"))
            .and(authorized())
            .and(body_string_contains("\"initialize\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {}}, "serverInfo": {"name": "remote", "version": "2"}}})))
            .with_priority(1)
            .mount(&mcp)
            .await;
        Mock::given(method("POST"))
            .and(authorized())
            .and(body_string_contains("notifications/initialized"))
            .respond_with(ResponseTemplate::new(202))
            .with_priority(1)
            .mount(&mcp)
            .await;
        Mock::given(method("POST"))
            .and(authorized())
            .and(body_string_contains("tools/list"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": 2, "result": {"tools": [
                    {"name": "whoami", "inputSchema": {"type": "object"}}]}})))
            .with_priority(1)
            .mount(&mcp)
            .await;
        let metadata = format!("{}/.well-known/oauth-protected-resource/mcp", mcp.uri());
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).insert_header(
                "WWW-Authenticate",
                format!("Bearer resource_metadata=\"{metadata}\"").as_str(),
            ))
            .with_priority(10)
            .mount(&mcp)
            .await;
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-protected-resource/mcp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "resource": format!("{}/mcp", mcp.uri()),
                "authorization_servers": [authorization.uri()],
                "scopes_supported": ["tools.read"]})))
            .mount(&mcp)
            .await;
        mcp
    }

    async fn authorization_server() -> MockServer {
        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-authorization-server"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
                "code_challenge_methods_supported": ["S256"]})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/register"))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(json!({"client_id": "client-1"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=code-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "access-1", "token_type": "Bearer",
                "expires_in": 3600, "refresh_token": "refresh-1"})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .and(body_string_contains("refresh_token=refresh-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "access-2", "token_type": "bearer", "expires_in": 3600})))
            .mount(&server)
            .await;
        server
    }

    /// The MCP server, with the authorization server's port explicitly
    /// allowed (both listen on 127.0.0.1).
    fn remote(mcp: &MockServer, authorization: &MockServer) -> McpServerConfig {
        McpServerConfig {
            name: "remote".into(),
            transport: McpTransport::Http,
            url: Some(format!("{}/mcp", mcp.uri())),
            oauth: Some(McpOAuthConfig::default()),
            allowed_hosts: vec!["127.0.0.1".into()],
            allowed_ports: vec![mcp.address().port(), authorization.address().port()],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn sign_in_with_pkce_then_refresh_when_the_server_refuses_the_token() {
        let authorization = authorization_server().await;
        let mcp = protected_mcp(&authorization).await;
        let server = remote(&mcp, &authorization);

        let pending = start_login(&server, &ProcessSandboxSettings::default(), None)
            .await
            .unwrap();
        let asked = query(pending.url());
        assert!(pending
            .url()
            .starts_with(&format!("{}/authorize?", authorization.uri())));
        assert_eq!(asked["response_type"], "code");
        assert_eq!(asked["client_id"], "client-1");
        assert_eq!(asked["code_challenge_method"], "S256");
        assert_eq!(asked["resource"], format!("{}/mcp", mcp.uri()));
        assert_eq!(asked["scope"], "tools.read");
        assert!(asked["redirect_uri"].starts_with("http://127.0.0.1:"));
        // The browser: a stranger's redirect is ignored, ours completes it.
        let redirect = asked["redirect_uri"].clone();
        let state = asked["state"].clone();
        let browser = tokio::spawn(async move {
            let client = reqwest::Client::new();
            let forged = client
                .get(format!("{redirect}?code=evil&state=wrong"))
                .send()
                .await
                .unwrap();
            assert_eq!(forged.status(), 400);
            client
                .get(format!("{redirect}?code=code-1&state={state}"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        });
        let tokens = pending
            .finish(std::time::Duration::from_secs(20))
            .await
            .unwrap();
        assert!(browser.await.unwrap().contains("Signed in"));
        assert_eq!(tokens.access_token, "access-1");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh-1"));
        assert_eq!(tokens.client_id, "client-1");
        assert!(!format!("{tokens:?}").contains("access-1"));
        // The token request proved possession of the PKCE verifier.
        let exchange = authorization
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .find(|request| {
                request.url.path() == "/token"
                    && String::from_utf8_lossy(&request.body).contains("authorization_code")
            })
            .unwrap();
        let form: std::collections::HashMap<String, String> =
            url_form(&String::from_utf8_lossy(&exchange.body));
        let verifier = &form["code_verifier"];
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
            ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()),
        );
        assert_eq!(challenge, asked["code_challenge"]);
        assert_eq!(form["redirect_uri"], asked["redirect_uri"]);

        // The kernel connects with the stored sign-in. The server refuses
        // access-1, so the kernel refreshes once, retries, and stores the
        // new token.
        let kernel = AgentKernelImpl::new().unwrap();
        let store = kernel.mcp().secret_store();
        tokens.save(store.as_ref(), "remote").unwrap();
        kernel
            .configure_mcp(McpConfig {
                servers: vec![server.clone()],
                ..Default::default()
            })
            .unwrap();
        let status = kernel.connect_mcp_servers().await;
        assert_eq!(status[0].tools, ["mcp__remote__whoami"], "{status:?}");
        let stored = TokenSet::load(store.as_ref(), "remote", server.url.as_deref().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(stored.access_token, "access-2");
        assert_eq!(stored.refresh_token.as_deref(), Some("refresh-1"));
        assert!(!format!("{status:?}").contains("access-"));
        kernel.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn without_a_sign_in_the_server_is_not_contacted_and_the_error_says_what_to_do() {
        let authorization = authorization_server().await;
        let mcp = protected_mcp(&authorization).await;
        let kernel = AgentKernelImpl::new().unwrap();
        kernel
            .configure_mcp(McpConfig {
                servers: vec![remote(&mcp, &authorization)],
                ..Default::default()
            })
            .unwrap();
        let status = kernel.connect_mcp_servers().await;
        let error = status[0].last_error.clone().unwrap();
        assert!(error.contains("starlings mcp login remote"), "{error}");
        assert!(mcp.received_requests().await.unwrap().is_empty());

        // An expired sign-in whose refresh is refused asks for a new one.
        let store = kernel.mcp().secret_store();
        TokenSet {
            access_token: "stale".into(),
            refresh_token: Some("revoked".into()),
            expires_at: Some(0),
            scope: None,
            token_endpoint: format!("{}/token", authorization.uri()),
            client_id: "client-1".into(),
            client_secret: None,
            resource: format!("{}/mcp", mcp.uri()),
        }
        .save(store.as_ref(), "remote")
        .unwrap();
        let report = kernel.mcp().test("remote").await;
        let error = report.error.unwrap();
        assert!(
            error.contains("refresh failed") && error.contains("starlings mcp login remote"),
            "{error}"
        );
    }

    /// An MCP server whose 401 names `hint` as its metadata document.
    async fn hinting(hint: &str) -> MockServer {
        let mcp = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).insert_header(
                "WWW-Authenticate",
                format!("Bearer resource_metadata=\"{hint}\"").as_str(),
            ))
            .mount(&mcp)
            .await;
        mcp
    }

    /// URLs the server chooses are reached only through its egress policy:
    /// metadata addresses, private and loopback addresses behind a name, and
    /// hosts that are not on its allow-list are refused before any request.
    #[tokio::test]
    async fn sign_in_urls_from_the_server_cannot_reach_other_hosts() {
        let settings = ProcessSandboxSettings {
            denied_network_hosts: vec!["blocked.example.com".into()],
            ..Default::default()
        };
        for (hint, extra_host, expected) in [
            (
                "https://169.254.169.254/latest/meta-data",
                None,
                "egress policy",
            ),
            ("http://169.254.169.254/latest/meta-data", None, "https"),
            (
                "https://10.0.0.5/.well-known/oauth-protected-resource",
                None,
                "egress policy",
            ),
            // A name on the allow-list that resolves to a loopback address.
            (
                "https://localhost/.well-known/oauth-protected-resource",
                Some("localhost"),
                "non-public",
            ),
            (
                "https://blocked.example.com/.well-known/oauth-protected-resource",
                Some("blocked.example.com"),
                "deny list",
            ),
        ] {
            let mcp = hinting(hint).await;
            let mut server = remote(&mcp, &mcp);
            // 443 is allowed, so the host itself is what is judged.
            server.allowed_ports.push(443);
            server.allowed_hosts.extend(extra_host.map(str::to_string));
            let error = match start_login(&server, &settings, None).await {
                Err(LoginError::Failed(reason)) => reason,
                other => panic!("{hint}: {:?}", other.map(|_| ())),
            };
            assert!(error.contains(expected), "{hint}: {error}");
        }
        // Another host is not contacted; the operator is asked to allow it.
        let mcp = hinting("https://auth.example.net/.well-known/oauth-protected-resource").await;
        let mut server = remote(&mcp, &mcp);
        server.allowed_ports.push(443);
        assert_eq!(
            start_login(&server, &settings, None).await.err(),
            Some(LoginError::HostNotAllowed("auth.example.net".into()))
        );
        // An authorization server on another host, named by same-host
        // metadata, is refused the same way.
        let authorization = authorization_server().await;
        let mcp = protected_mcp(&authorization).await;
        let mut server = remote(&mcp, &authorization);
        server
            .allowed_ports
            .retain(|port| *port == mcp.address().port());
        let error = start_login(&server, &settings, None).await.err().unwrap();
        assert!(error.to_string().contains("egress policy"), "{error}");
        assert!(authorization.received_requests().await.unwrap().is_empty());
    }

    /// A browser on another machine cannot reach the loopback redirect: the
    /// operator pastes the address it was sent to instead.
    #[tokio::test]
    async fn sign_in_by_pasting_the_redirect_address() {
        let authorization = authorization_server().await;
        let mcp = protected_mcp(&authorization).await;
        let server = remote(&mcp, &authorization);
        let settings = ProcessSandboxSettings::default();

        let pending = start_login(&server, &settings, None).await.unwrap();
        let asked = query(pending.url());
        let forged = format!("{}?code=code-1&state=someone-else", asked["redirect_uri"]);
        let error = pending.finish_with_redirect(&forged).await.unwrap_err();
        assert!(error.contains("another sign-in"), "{error}");

        let pending = start_login(&server, &settings, None).await.unwrap();
        let asked = query(pending.url());
        let pasted = format!(
            "{}?code=code-1&state={}\n",
            asked["redirect_uri"], asked["state"]
        );
        let tokens = pending.finish_with_redirect(&pasted).await.unwrap();
        assert_eq!(tokens.access_token, "access-1");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh-1"));
    }

    /// The device flow: a code to type on any device, then polling the
    /// token endpoint until the operator has approved.
    #[tokio::test]
    async fn sign_in_with_a_device_code() {
        use kernel::mcp::oauth::start_device_login;
        let authorization = authorization_server().await;
        let mcp = protected_mcp(&authorization).await;
        let server = remote(&mcp, &authorization);
        let settings = ProcessSandboxSettings::default();

        // This authorization server offers no device sign-in.
        let error = start_device_login(&server, &settings, None)
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("no device sign-in"), "{error}");

        let base = authorization.uri();
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-authorization-server"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
                "device_authorization_endpoint": format!("{base}/device"),
                "code_challenge_methods_supported": ["S256"]})))
            .with_priority(1)
            .mount(&authorization)
            .await;
        Mock::given(method("POST"))
            .and(path("/device"))
            .and(body_string_contains("client_id=client-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "device-1", "user_code": "WDJB-MJHT",
                "verification_uri": format!("{base}/activate"),
                "verification_uri_complete": format!("{base}/activate?user_code=WDJB-MJHT"),
                "expires_in": 600, "interval": 1})))
            .mount(&authorization)
            .await;
        // Not approved yet, then asked to slow down, then approved.
        for (error, priority) in [("authorization_pending", 1), ("slow_down", 2)] {
            Mock::given(method("POST"))
                .and(path("/token"))
                .and(body_string_contains("device_code=device-1"))
                .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": error})))
                .up_to_n_times(1)
                .with_priority(priority)
                .mount(&authorization)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("device_code=device-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "access-device", "token_type": "Bearer",
                "expires_in": 3600, "refresh_token": "refresh-device"})))
            .with_priority(5)
            .mount(&authorization)
            .await;

        let pending = start_device_login(&server, &settings, None).await.unwrap();
        assert_eq!(pending.user_code(), "WDJB-MJHT");
        assert_eq!(pending.verification_uri(), format!("{base}/activate"));
        assert!(pending
            .verification_uri_complete()
            .unwrap()
            .ends_with("user_code=WDJB-MJHT"));
        let tokens = pending
            .finish(std::time::Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "access-device");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh-device"));
        assert_eq!(tokens.client_id, "client-1");
        let polls = authorization
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| request.url.path() == "/token")
            .count();
        assert_eq!(polls, 3);
        let grant = authorization
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .find(|request| request.url.path() == "/token")
            .map(|request| url_form(&String::from_utf8_lossy(&request.body)))
            .unwrap();
        assert_eq!(
            grant["grant_type"],
            "urn:ietf:params:oauth:grant-type:device_code"
        );

        // A refused sign-in ends the wait with the reason.
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("device_code=device-1"))
            .respond_with(
                ResponseTemplate::new(400).set_body_json(json!({"error": "access_denied"})),
            )
            .with_priority(1)
            .mount(&authorization)
            .await;
        let refused = start_device_login(&server, &settings, None)
            .await
            .unwrap()
            .finish(std::time::Duration::from_secs(60))
            .await
            .unwrap_err();
        assert!(refused.contains("refused"), "{refused}");
    }

    fn url_form(body: &str) -> std::collections::HashMap<String, String> {
        reqwest::Url::parse(&format!("http://x/?{body}"))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }
}

/// Remote transports against a small local HTTP server that can hold a
/// stream open: the older HTTP+SSE transport, and Streamable HTTP with a
/// server that asks the client for things and announces changes.
mod remote_sessions {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    struct Request {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: Value,
    }

    async fn read_request(stream: &mut TcpStream) -> Option<Request> {
        let mut buffer = Vec::new();
        let head_end = loop {
            if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break at;
            }
            let mut chunk = [0u8; 4096];
            let read = stream.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
        };
        let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split_whitespace();
        let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
        let headers: HashMap<String, String> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_string()))
            .collect();
        let length: usize = headers
            .get("content-length")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let mut body = buffer[head_end + 4..].to_vec();
        while body.len() < length {
            let mut chunk = [0u8; 4096];
            let read = stream.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            body.extend_from_slice(&chunk[..read]);
        }
        Some(Request {
            method,
            path,
            headers,
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        })
    }

    async fn respond(stream: &mut TcpStream, status: &str, extra: &str, body: &str) {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
            body.len()
        );
        let _ = stream.write_all(format!("{head}{body}").as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    async fn json_response(stream: &mut TcpStream, extra: &str, body: Value) {
        let extra = format!("Content-Type: application/json\r\n{extra}");
        respond(stream, "200 OK", &extra, &body.to_string()).await;
    }

    /// Start a response whose body is an event stream that stays open.
    async fn open_stream(stream: &mut TcpStream) {
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.flush().await;
    }

    async fn event(stream: &mut TcpStream, name: &str, data: &str) {
        let _ = stream
            .write_all(format!("event: {name}\r\ndata: {data}\r\n\r\n").as_bytes())
            .await;
        let _ = stream.flush().await;
    }

    fn remote(name: &str, transport: McpTransport, port: u16, path: &str) -> McpServerConfig {
        McpServerConfig {
            name: name.into(),
            transport,
            url: Some(format!("http://127.0.0.1:{port}{path}")),
            allowed_hosts: vec!["127.0.0.1".into()],
            allowed_ports: vec![port],
            ..Default::default()
        }
    }

    fn result_of(request: &Request, tools: &[&str]) -> Value {
        let result = match request.body["method"].as_str() {
            Some("initialize") => json!({"protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}}, "serverInfo": {"name": "mini", "version": "1"}}),
            Some("tools/list") => json!({"tools": tools.iter().map(|name| json!({
                "name": name, "inputSchema": {"type": "object"}})).collect::<Vec<_>>()}),
            Some("tools/call") => json!({"content": [{"type": "text",
                "text": format!("called {}", request.body["params"]["name"].as_str().unwrap_or(""))}]}),
            _ => json!({}),
        };
        json!({"jsonrpc": "2.0", "id": request.body["id"], "result": result})
    }

    /// A server of the older transport: `GET /sse` is the event stream,
    /// which names `/messages?session=one`; a POST anywhere else is refused
    /// with 405, as such servers refuse Streamable HTTP.
    async fn legacy_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let events: Arc<tokio::sync::Mutex<Option<TcpStream>>> = Arc::default();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let events = events.clone();
                tokio::spawn(async move {
                    let Some(request) = read_request(&mut stream).await else {
                        return;
                    };
                    match (request.method.as_str(), request.path.as_str()) {
                        ("GET", "/sse") => {
                            // Held until the stream is stored, so a message
                            // posted at once still finds it.
                            let mut slot = events.lock().await;
                            open_stream(&mut stream).await;
                            event(&mut stream, "endpoint", "/messages?session=one").await;
                            *slot = Some(stream);
                        }
                        ("POST", "/messages?session=one") => {
                            if request.body.get("id").is_some() {
                                let reply = result_of(&request, &["legacy_echo"]);
                                if let Some(events) = events.lock().await.as_mut() {
                                    event(events, "message", &reply.to_string()).await;
                                }
                            }
                            respond(&mut stream, "202 Accepted", "", "").await;
                        }
                        _ => respond(&mut stream, "405 Method Not Allowed", "", "").await,
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn the_older_http_sse_transport_is_spoken_and_fallen_back_to() {
        for (transport, fallback, works) in [
            (McpTransport::Sse, true, true),
            // Streamable HTTP is refused with 405: the event stream is tried.
            (McpTransport::Http, true, true),
            (McpTransport::Http, false, false),
        ] {
            let port = legacy_server().await;
            let kernel = AgentKernelImpl::new().unwrap();
            kernel
                .configure_mcp(McpConfig {
                    legacy_sse_fallback: fallback,
                    servers: vec![remote("old", transport, port, "/sse")],
                    ..Default::default()
                })
                .unwrap();
            let status = kernel.connect_mcp_servers().await;
            if !works {
                let error = status[0].last_error.clone().unwrap();
                assert!(error.contains("405") && error.contains("sse"), "{error}");
                continue;
            }
            assert_eq!(status[0].tools, ["mcp__old__legacy_echo"], "{status:?}");
            assert_eq!(status[0].server.as_deref(), Some("mini 1"));
            let standard = agent(&kernel, "standard").await;
            let result = approved_call(&kernel, standard, "mcp__old__legacy_echo", json!({}))
                .await
                .unwrap();
            assert_eq!(result["content"], "called legacy_echo");
            assert_eq!(result["trust"], UNTRUSTED_MCP_CONTENT);
            kernel.shutdown().await.unwrap();
        }
    }

    #[tokio::test]
    async fn an_event_stream_that_names_another_origin_is_refused() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                if read_request(&mut stream).await.is_some() {
                    open_stream(&mut stream).await;
                    event(&mut stream, "endpoint", "http://169.254.169.254/messages").await;
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            }
        });
        let kernel = AgentKernelImpl::new().unwrap();
        kernel
            .configure_mcp(McpConfig {
                servers: vec![remote("old", McpTransport::Sse, port, "/sse")],
                ..Default::default()
            })
            .unwrap();
        let status = kernel.connect_mcp_servers().await;
        let error = status[0].last_error.clone().unwrap();
        assert!(error.contains("another origin"), "{error}");
    }

    #[derive(Default)]
    struct Session {
        /// The standalone stream (`GET /mcp`).
        events: tokio::sync::Mutex<Option<TcpStream>>,
        /// The answer the client posted to the server's own request.
        answered: tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<Value>>>,
        grown: std::sync::atomic::AtomicBool,
        /// Webhook deliveries: the signature header and the body.
        hooks: Mutex<Vec<(String, Value)>>,
    }

    /// A Streamable HTTP server. `tools/call` of `ask` answers with an event
    /// stream on which it first asks the client for a completion; `grow`
    /// adds a tool and announces it on the standalone stream. `/hook` takes
    /// webhook deliveries.
    async fn streaming_server() -> (u16, Arc<Session>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let session = Arc::new(Session::default());
        let shared = session.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let session = shared.clone();
                tokio::spawn(async move {
                    use std::sync::atomic::Ordering;
                    let Some(request) = read_request(&mut stream).await else {
                        return;
                    };
                    if request.path == "/hook" {
                        let signature = request
                            .headers
                            .get("x-starlings-signature")
                            .cloned()
                            .unwrap_or_default();
                        session
                            .hooks
                            .lock()
                            .unwrap()
                            .push((signature, request.body));
                        return respond(&mut stream, "204 No Content", "", "").await;
                    }
                    if request.method == "GET" {
                        open_stream(&mut stream).await;
                        *session.events.lock().await = Some(stream);
                        return;
                    }
                    let body = &request.body;
                    let name = body["params"]["name"].as_str().unwrap_or_default();
                    match body["method"].as_str() {
                        // The client's answer to `srv-1`.
                        None if body["id"] == "srv-1" => {
                            if let Some(waiting) = session.answered.lock().await.take() {
                                let _ = waiting.send(body.clone());
                            }
                            respond(&mut stream, "202 Accepted", "", "").await;
                        }
                        Some("tools/call") if name == "ask" => {
                            let (sender, answered) = tokio::sync::oneshot::channel();
                            *session.answered.lock().await = Some(sender);
                            open_stream(&mut stream).await;
                            let ask = json!({"jsonrpc": "2.0", "id": "srv-1",
                                "method": "sampling/createMessage",
                                "params": {"maxTokens": 100, "messages": [{"role": "user",
                                    "content": {"type": "text", "text": "name a color"}}]}});
                            event(&mut stream, "message", &ask.to_string()).await;
                            let answer = answered.await.unwrap_or(Value::Null);
                            let reply = json!({"jsonrpc": "2.0", "id": body["id"], "result": {
                                "content": [{"type": "text", "text": format!("the model said {}",
                                    answer["result"]["content"]["text"].as_str().unwrap_or("nothing"))}]}});
                            event(&mut stream, "message", &reply.to_string()).await;
                            let _ = stream.shutdown().await;
                        }
                        Some(method) if method.starts_with("notifications/") => {
                            respond(&mut stream, "202 Accepted", "", "").await;
                        }
                        Some(method) => {
                            let tools: &[&str] = if session.grown.load(Ordering::SeqCst) {
                                &["ask", "grow", "late"]
                            } else {
                                &["ask", "grow"]
                            };
                            let reply = result_of(&request, tools);
                            let extra = if method == "initialize" {
                                "Mcp-Session-Id: s-1\r\n"
                            } else {
                                ""
                            };
                            json_response(&mut stream, extra, reply).await;
                            if method == "tools/call" && name == "grow" {
                                session.grown.store(true, Ordering::SeqCst);
                                if let Some(events) = session.events.lock().await.as_mut() {
                                    let changed = json!({"jsonrpc": "2.0",
                                        "method": "notifications/tools/list_changed"});
                                    event(events, "message", &changed.to_string()).await;
                                }
                            }
                        }
                        None => respond(&mut stream, "400 Bad Request", "", "").await,
                    }
                });
            }
        });
        (port, session)
    }

    struct Blue;

    #[async_trait::async_trait]
    impl kernel::mcp::sampling::SamplingHandler for Blue {
        async fn sample(
            &self,
            _server: &str,
            request: kernel::mcp::sampling::SamplingRequest,
        ) -> Result<kernel::mcp::sampling::SamplingAnswer, String> {
            assert_eq!(request.messages[0].content, "name a color");
            assert_eq!(request.max_tokens, Some(100));
            Ok(kernel::mcp::sampling::SamplingAnswer {
                text: "blue".into(),
                model: "test".into(),
                truncated: false,
            })
        }
    }

    #[tokio::test]
    async fn a_streamable_server_samples_mid_call_and_announces_changes_between_calls() {
        const SECRET: &str = "STARLINGS_TEST_MCP_EVENT_SECRET";
        std::env::set_var(SECRET, "hook-secret");
        let (port, session) = streaming_server().await;
        let kernel = AgentKernelImpl::new().unwrap();
        kernel.mcp().set_sampling_handler(Arc::new(Blue));
        kernel
            .configure_mcp(McpConfig {
                events: kernel::mcp::events::McpEventsConfig {
                    webhook_url: Some(format!("http://127.0.0.1:{port}/hook")),
                    secret_env: Some(SECRET.into()),
                    events: Vec::new(),
                },
                servers: vec![remote("live", McpTransport::Http, port, "/mcp")],
                ..Default::default()
            })
            .unwrap();
        let status = kernel.connect_mcp_servers().await;
        assert_eq!(
            status[0].tools,
            ["mcp__live__ask", "mcp__live__grow"],
            "{status:?}"
        );
        let standard = agent(&kernel, "standard").await;
        let result = approved_call(&kernel, standard, "mcp__live__ask", json!({}))
            .await
            .unwrap();
        assert_eq!(result["content"], "the model said blue");

        // The standalone stream is open before the change is announced.
        for _ in 0..200 {
            if session.events.lock().await.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(session.events.lock().await.is_some());
        approved_call(&kernel, standard, "mcp__live__grow", json!({}))
            .await
            .unwrap();
        let mut tools = Vec::new();
        for _ in 0..300 {
            tools = kernel.mcp().status().await[0].tools.clone();
            if tools.len() == 3 && !session.hooks.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            tools,
            ["mcp__live__ask", "mcp__live__grow", "mcp__live__late"]
        );
        // The announcement was also delivered to the webhook, signed.
        let (signature, body) = session.hooks.lock().unwrap()[0].clone();
        assert_eq!(body["source"], "mcp");
        assert_eq!(body["server"], "live");
        assert_eq!(body["event"], "tools/list_changed");
        assert!(
            signature.starts_with("sha256=") && signature.len() == 7 + 64,
            "{signature}"
        );
        kernel.shutdown().await.unwrap();
    }
}
