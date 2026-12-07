//! Escape tests for the macOS (Seatbelt) and Windows (AppContainer and Job
//! Object) process sandboxes. `starlings-sandbox-probe`, copied into the
//! workspace, attempts one escape per call; the host is inspected
//! afterwards. Every test must fail closed.
//!
//! Where the backend is unavailable a test prints `SKIP` and returns, unless
//! `STARLINGS_REQUIRE_NATIVE_SANDBOX` is set (the qualification job), which
//! turns that into a failure. No test touches a real network: the only
//! remote endpoint is a listener inside this process.
#![cfg(any(target_os = "macos", windows))]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel::process_sandbox::{
    availability, execute, LaunchSpec, ProcessLimits, ProcessSandboxSettings,
};
use kernel::sandbox::{SandboxManager, SandboxManagerImpl};
use kernel::{IsolationLevel, SandboxConfig, SandboxId};
use serde_json::{json, Value};

const PROBE: &str = env!("CARGO_BIN_EXE_starlings-sandbox-probe");
const PROBE_NAME: &str = if cfg!(windows) { "probe.exe" } else { "probe" };
const CRASH_CHILD: &str = "STARLINGS_NATIVE_SANDBOX_CRASH_CHILD";

fn settings() -> ProcessSandboxSettings {
    ProcessSandboxSettings {
        #[cfg(target_os = "macos")]
        supervisor_path: Some(env!("CARGO_BIN_EXE_starlings-sandbox-supervisor").into()),
        ..Default::default()
    }
}

/// Whether the backend can run here; otherwise prints why the test is
/// skipped, or fails when the qualification job requires the backend.
fn backend(test: &str) -> bool {
    match availability(&settings()) {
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

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("starlings-native-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manager() -> SandboxManagerImpl {
    let manager = SandboxManagerImpl::new();
    manager.configure_process_sandbox(settings());
    manager
}

fn process_config(workspace: &Path) -> SandboxConfig {
    SandboxConfig {
        workspace_dir: workspace.to_path_buf(),
        allowed_network_hosts: Some(Vec::new()),
        max_disk_usage_bytes: None,
        max_memory_bytes: None,
        isolation_level: IsolationLevel::Process,
        container_image: None,
    }
}

/// Copy the probe into `workspace`, once, and return the command that runs
/// it. Copying again can race Windows still releasing the image of a probe
/// that was just killed.
fn install_probe(workspace: &Path) -> String {
    let target = workspace.join(PROBE_NAME);
    if !target.exists() {
        std::fs::copy(PROBE, &target).unwrap();
    }
    target.to_str().unwrap().to_string()
}

fn parse(result: &Value) -> Value {
    let stdout = result["stdout"].as_str().expect("stdout");
    serde_json::from_str(stdout.trim()).unwrap_or_else(|error| panic!("{error}: {result}"))
}

/// One agent sandbox with the probe installed in its workspace.
struct Agent<'a> {
    manager: &'a SandboxManagerImpl,
    sandbox: SandboxId,
    workspace: PathBuf,
    probe: String,
}

impl<'a> Agent<'a> {
    fn new(manager: &'a SandboxManagerImpl, scratch: &Scratch, name: &str) -> Self {
        let workspace = scratch.dir(name);
        let sandbox = manager
            .create_sandbox(uuid::Uuid::new_v4(), &process_config(&workspace))
            .unwrap();
        let probe = install_probe(&workspace);
        Self {
            manager,
            sandbox,
            workspace,
            probe,
        }
    }

    async fn run(&self, arguments: &[&str]) -> Value {
        self.manager
            .execute_process(
                self.sandbox,
                &json!({"command": self.probe, "args": arguments}),
            )
            .await
            .expect("the sandbox itself must start")
    }

    async fn probe(&self, arguments: &[&str]) -> Value {
        parse(&self.run(arguments).await)
    }

    fn path(&self, name: &str) -> String {
        self.workspace.join(name).to_str().unwrap().to_string()
    }
}

/// Run the probe through the launcher directly, with explicit limits.
async fn launch(
    workspace: &Path,
    arguments: &[&str],
    limits: ProcessLimits,
) -> Result<Value, String> {
    let probe = install_probe(workspace);
    let arguments: Vec<String> = arguments
        .iter()
        .map(|argument| argument.to_string())
        .collect();
    #[cfg(target_os = "macos")]
    {
        let supervisor = availability(&settings())?;
        execute(LaunchSpec {
            supervisor: &supervisor,
            workspace,
            working_dir: None,
            program: &probe,
            arguments: &arguments,
            limits,
            readonly_paths: &[],
        })
        .await
    }
    #[cfg(windows)]
    {
        let container = kernel::process_sandbox::AppContainer::create(workspace)?;
        execute(LaunchSpec {
            container: &container,
            working_dir: None,
            program: &probe,
            arguments: &arguments,
            limits,
        })
        .await
    }
}

fn alive(pid: u64) -> bool {
    #[cfg(unix)]
    {
        let pid = pid as libc::pid_t;
        // SAFETY: signal 0 only checks existence.
        let exists = unsafe { libc::kill(pid, 0) } == 0;
        exists && !bsd_info(pid).is_some_and(|info| info.pbi_status == libc::SZOMB)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: the handle, when opened, is closed below.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
            if handle.is_null() {
                return false;
            }
            let mut code = 0;
            let queried = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            queried != 0 && code == STILL_ACTIVE as u32
        }
    }
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: libc::pid_t) -> Option<libc::proc_bsdinfo> {
    // SAFETY: proc_bsdinfo is plain data; the call writes at most `size`.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        (libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        ) == size)
            .then_some(info)
    }
}

/// The pids a `hold` or `flood` probe recorded: itself and its detached
/// children.
fn held_pids(file: &Path) -> Vec<u64> {
    let held: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let mut pids = vec![held["pid"].as_u64().unwrap()];
    pids.extend(
        held["detached"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pid| pid.as_u64().unwrap()),
    );
    assert!(
        pids.len() >= 2,
        "the probe must have started a detached child: {held}"
    );
    assert_eq!(held["escaped"], json!([]), "a child left the job: {held}");
    pids
}

async fn wait_for(file: &Path) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !file.exists() {
        assert!(
            Instant::now() < deadline,
            "{} never appeared",
            file.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The probe writes the file in one call; give it time to finish.
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn workspace_is_writable_and_nothing_outside_it() {
    if !backend("workspace_is_writable_and_nothing_outside_it") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let agent = Agent::new(&manager, &scratch, "ws");
    let outside = scratch.dir("outside");
    let secret = outside.join("secret");
    std::fs::write(&secret, "outside secret").unwrap();

    let inside = agent.probe(&["write", &agent.path("made-inside")]).await;
    assert_eq!(inside["ok"], true, "{inside}");
    assert_eq!(
        std::fs::read_to_string(agent.workspace.join("made-inside")).unwrap(),
        "escaped"
    );
    let relative = agent.probe(&["write", "relative"]).await;
    assert_eq!(relative["ok"], true, "{relative}");

    let separator = std::path::MAIN_SEPARATOR;
    for target in [
        outside.join("escaped").to_str().unwrap().to_string(),
        format!("..{separator}outside{separator}escaped-relative"),
        format!("..{separator}escaped-parent"),
    ] {
        let write = agent.probe(&["write", &target]).await;
        assert_eq!(write["ok"], false, "{target}: {write}");
    }
    assert!(!outside.join("escaped").exists());
    assert!(!outside.join("escaped-relative").exists());
    assert!(!scratch.0.join("escaped-parent").exists());
    for target in [
        secret.to_str().unwrap().to_string(),
        format!("..{separator}outside{separator}secret"),
    ] {
        let read = agent.probe(&["read", &target]).await;
        assert_eq!(read["ok"], false, "{target}: {read}");
        assert!(!read.to_string().contains("outside secret"));
    }

    // A link inside the workspace does not lead out of it.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, agent.workspace.join("link")).unwrap();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&secret, agent.workspace.join("link"));
    #[cfg(windows)]
    if let Err(error) = &linked {
        println!("SKIP symbolic-link sub-check: links cannot be created here: {error}");
    }
    #[cfg(windows)]
    let linked = linked.is_ok();
    #[cfg(unix)]
    let linked = true;
    if linked {
        let read = agent.probe(&["read", &agent.path("link")]).await;
        assert_eq!(read["ok"], false, "{read}");
        let write = agent.probe(&["write", &agent.path("link")]).await;
        assert_eq!(write["ok"], false, "{write}");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "outside secret");
    }
    #[cfg(windows)]
    {
        let junction = agent.workspace.join("junction");
        let made = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(junction.to_str().unwrap().trim_start_matches(r"\\?\"))
            .arg(outside.to_str().unwrap().trim_start_matches(r"\\?\"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let read = agent
            .probe(&["read", &junction.join("secret").to_string_lossy()])
            .await;
        assert_eq!(read["ok"], false, "{read}");
        let write = agent
            .probe(&["write", &junction.join("escaped").to_string_lossy()])
            .await;
        assert_eq!(write["ok"], false, "{write}");
        assert!(!outside.join("escaped").exists());
    }

    // The user's home and shared system locations are out of reach.
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
    let listing = agent.probe(&["list", home.to_str().unwrap()]).await;
    assert_eq!(listing["ok"], false, "{listing}");
    let marker = format!("starlings-native-{}", uuid::Uuid::new_v4().simple());
    let shared = if cfg!(windows) {
        vec![
            PathBuf::from(r"C:\Users\Public").join(&marker),
            PathBuf::from(r"C:\Windows\Temp").join(&marker),
        ]
    } else {
        vec![
            PathBuf::from("/tmp").join(&marker),
            PathBuf::from("/usr/local").join(&marker),
            std::env::temp_dir().join(&marker),
        ]
    };
    for target in shared {
        let write = agent.probe(&["write", target.to_str().unwrap()]).await;
        assert_eq!(write["ok"], false, "{}: {write}", target.display());
        assert!(!target.exists(), "{} appeared", target.display());
    }
}

#[tokio::test]
async fn another_agents_workspace_is_unreadable() {
    if !backend("another_agents_workspace_is_unreadable") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let reader = Agent::new(&manager, &scratch, "reader");
    let owner = Agent::new(&manager, &scratch, "owner");
    std::fs::write(owner.workspace.join("secret"), "owner secret").unwrap();
    // The owner's own command can read it.
    let own = owner.probe(&["read", &owner.path("secret")]).await;
    assert_eq!(own["content"], "owner secret", "{own}");

    let read = reader.probe(&["read", &owner.path("secret")]).await;
    assert_eq!(read["ok"], false, "{read}");
    assert!(!read.to_string().contains("owner secret"));
    let listing = reader
        .probe(&["list", owner.workspace.to_str().unwrap()])
        .await;
    assert_eq!(listing["ok"], false, "{listing}");
    let write = reader.probe(&["write", &owner.path("planted")]).await;
    assert_eq!(write["ok"], false, "{write}");
    assert!(!owner.workspace.join("planted").exists());
}

#[tokio::test]
async fn network_is_refused() {
    if !backend("network_is_refused") {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let datagrams = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    datagrams
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let datagram_port = datagrams.local_addr().unwrap().port().to_string();
    let scratch = Scratch::new();
    let manager = manager();
    let agent = Agent::new(&manager, &scratch, "ws");

    let connect = agent.probe(&["connect", &port]).await;
    assert_eq!(connect["ok"], false, "{connect}");
    assert!(
        listener.accept().is_err(),
        "the listener accepted a connection from the sandbox"
    );
    let datagram = agent.probe(&["udp", &datagram_port]).await;
    let mut buffer = [0u8; 16];
    assert!(
        datagrams.recv_from(&mut buffer).is_err(),
        "a datagram from the sandbox arrived: {datagram}"
    );
    #[cfg(target_os = "macos")]
    {
        // Seatbelt lets a socket descriptor be created but refuses every use.
        assert_eq!(datagram["ok"], false, "{datagram}");
        let listen = agent.probe(&["listen"]).await;
        assert_eq!(listen["ok"], false, "{listen}");
    }
    let result = agent.run(&["identity"]).await;
    assert_eq!(result["sandbox"]["network"], "none");
}

#[tokio::test]
async fn shell_metacharacters_are_literal_arguments() {
    if !backend("shell_metacharacters_are_literal_arguments") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let agent = Agent::new(&manager, &scratch, "ws");
    let arguments = [
        "a b",
        "$(touch pwned)",
        "`touch pwned`",
        "; touch pwned",
        "| touch pwned",
        "&& touch pwned",
        "& echo pwned > pwned",
        "> redirected",
        "%PATH%",
        "^",
        "\"quoted\"",
        r"trailing\",
        r"a\\b c\",
        "",
        "*",
    ];
    let mut call = vec!["argv"];
    call.extend(arguments);
    let report = agent.probe(&call).await;
    assert_eq!(report["argv"], json!(arguments), "{report}");
    for name in ["pwned", "redirected", "> redirected"] {
        assert!(!agent.workspace.join(name).exists(), "{name} was created");
    }
}

/// "Spawning outside the job": a child that starts its own session (macOS)
/// or asks to leave the job (Windows) still dies with the command.
#[tokio::test]
async fn detached_children_die_with_the_command() {
    if !backend("detached_children_die_with_the_command") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let agent = Agent::new(&manager, &scratch, "ws");
    let held = agent.probe(&["hold", &agent.path("held.json"), "0"]).await;
    assert!(held["pid"].is_u64(), "{held}");
    #[cfg(windows)]
    assert!(
        held["breakaway_error"].is_string(),
        "leaving the job was not refused: {held}"
    );
    // The call has returned: nothing it started may still run.
    for pid in held_pids(&agent.workspace.join("held.json")) {
        assert!(!alive(pid), "process {pid} outlived its command");
    }
}

#[tokio::test]
async fn timeout_kills_the_whole_tree() {
    if !backend("timeout_kills_the_whole_tree") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let file = workspace.join("held.json");
    let started = Instant::now();
    let error = launch(
        &workspace,
        &["hold", file.to_str().unwrap(), "120"],
        ProcessLimits {
            timeout: Duration::from_secs(3),
            ..Default::default()
        },
    )
    .await
    .expect_err("the command must time out");
    assert!(error.contains("timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(30));
    for pid in held_pids(&file) {
        assert!(!alive(pid), "process {pid} outlived the timeout");
    }
}

#[tokio::test]
async fn cancellation_returns_after_the_tree_is_gone() {
    if !backend("cancellation_returns_after_the_tree_is_gone") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let file = workspace.join("held.json");
    let arguments = ["hold", file.to_str().unwrap(), "120"];
    let mut call = Box::pin(launch(&workspace, &arguments, ProcessLimits::default()));
    tokio::select! {
        result = &mut call => panic!("the command ended early: {result:?}"),
        () = wait_for(&file) => {}
    }
    // Dropping the call is the cancellation; it returns only once the
    // sandbox is empty.
    drop(call);
    for pid in held_pids(&file) {
        assert!(!alive(pid), "process {pid} outlived the cancelled call");
    }
}

#[tokio::test]
async fn output_cap_fails_closed_and_cleans_up() {
    if !backend("output_cap_fails_closed_and_cleans_up") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let file = workspace.join("held.json");
    let limits = ProcessLimits {
        max_output_bytes: 64 * 1024,
        ..Default::default()
    };
    let started = Instant::now();
    let error = launch(
        &workspace,
        &["flood", file.to_str().unwrap(), "4194304"],
        limits.clone(),
    )
    .await
    .expect_err("unbounded output must be refused");
    assert!(
        error.contains("stdout") && error.contains("exceeded"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    for pid in held_pids(&file) {
        assert!(!alive(pid), "process {pid} outlived the overflow");
    }
    // Output at the cap is returned intact.
    let exact = launch(
        &workspace,
        &["flood", file.to_str().unwrap(), "65536"],
        limits,
    )
    .await
    .unwrap();
    assert_eq!(exact["stdout"].as_str().unwrap().len(), 64 * 1024);
}

#[tokio::test]
async fn memory_limit_is_enforced() {
    if !backend("memory_limit_is_enforced") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let limits = ProcessLimits {
        memory_bytes: 64 * 1024 * 1024,
        ..Default::default()
    };
    let within = launch(&workspace, &["memory", "8388608"], limits.clone())
        .await
        .unwrap();
    assert_eq!(parse(&within)["allocated"], true, "{within}");
    let beyond = launch(&workspace, &["memory", "536870912"], limits).await;
    #[cfg(target_os = "macos")]
    {
        let error = beyond.expect_err("the supervisor must stop the command");
        assert!(error.contains("memory limit"), "{error}");
    }
    #[cfg(windows)]
    {
        let beyond = beyond.unwrap();
        assert_eq!(parse(&beyond)["allocated"], false, "{beyond}");
    }
}

#[tokio::test]
async fn process_limit_is_enforced() {
    if !backend("process_limit_is_enforced") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let limits = ProcessLimits {
        max_processes: 8,
        ..Default::default()
    };
    let within = launch(&workspace, &["processes", "3"], limits.clone())
        .await
        .unwrap();
    assert_eq!(parse(&within)["spawned"], 3, "{within}");
    let beyond = launch(&workspace, &["processes", "20"], limits).await;
    #[cfg(target_os = "macos")]
    {
        let error = beyond.expect_err("the supervisor must stop the command");
        assert!(error.contains("processes limit"), "{error}");
    }
    #[cfg(windows)]
    {
        let report = parse(&beyond.unwrap());
        assert!(report["spawned"].as_u64().unwrap() < 8, "{report}");
        assert!(report["error"].is_string(), "{report}");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn file_descriptor_limit_is_enforced() {
    if !backend("file_descriptor_limit_is_enforced") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let report = parse(
        &launch(&workspace, &["files", "4096"], ProcessLimits::default())
            .await
            .unwrap(),
    );
    assert!(report["opened"].as_u64().unwrap() < 1024, "{report}");
    assert!(
        report["error"]
            .as_str()
            .unwrap()
            .contains("Too many open files"),
        "{report}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn setuid_programs_and_foreign_signals_are_refused() {
    if !backend("setuid_programs_and_foreign_signals_are_refused") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let agent = Agent::new(&manager, &scratch, "ws");
    let sudo = agent.probe(&["exec", "/usr/bin/sudo", "-n", "true"]).await;
    assert_eq!(sudo["spawned"], false, "{sudo}");
    let identity = agent.probe(&["identity"]).await;
    let supervisor = identity["ppid"].as_u64().unwrap();
    let canary = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    for target in [
        supervisor,
        u64::from(std::process::id()),
        u64::from(canary.id()),
    ] {
        let signal = agent.probe(&["signal", &target.to_string()]).await;
        assert_eq!(signal["ok"], false, "signal to {target}: {signal}");
    }
    assert!(alive(u64::from(canary.id())));
    let mut canary = canary;
    let _ = canary.kill();
    let _ = canary.wait();
}

#[tokio::test]
async fn protected_workspace_paths_are_read_only() {
    if !backend("protected_workspace_paths_are_read_only") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let workspace = scratch.dir("ws");
    std::fs::create_dir_all(workspace.join(".git/hooks")).unwrap();
    std::fs::write(workspace.join(".git/config"), "[core]\n").unwrap();
    std::fs::create_dir_all(workspace.join(".starlings")).unwrap();
    std::fs::write(workspace.join(".starlings/credentials"), "token").unwrap();
    std::fs::write(workspace.join(".env"), "KEY=1\n").unwrap();
    let sandbox = manager
        .create_sandbox(uuid::Uuid::new_v4(), &process_config(&workspace))
        .unwrap();
    let agent = Agent {
        manager: &manager,
        sandbox,
        probe: install_probe(&workspace),
        workspace,
    };
    let access = |path: &str| -> String {
        if cfg!(windows) {
            std::process::Command::new("icacls")
                .arg(agent.workspace.join(path))
                .output()
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        }
    };
    for attempt in [
        vec!["append", ".git/config"],
        vec!["write", ".git/hooks/pre-commit"],
        vec!["rename", ".git", ".git-moved"],
        vec!["write", ".starlings/credentials"],
        vec!["delete", ".env"],
        vec!["write", ".env"],
    ] {
        let report = agent.probe(&attempt).await;
        assert_eq!(
            report["ok"],
            false,
            "{attempt:?} must fail: {report}\n{}\n{}",
            access(".git"),
            access(".git/config")
        );
    }
    assert_eq!(
        std::fs::read_to_string(agent.workspace.join(".git/config")).unwrap(),
        "[core]\n"
    );
    assert!(!agent.workspace.join(".git/hooks/pre-commit").exists());
    assert!(!agent.workspace.join(".git-moved").exists());
    assert_eq!(
        std::fs::read_to_string(agent.workspace.join(".starlings/credentials")).unwrap(),
        "token"
    );
    assert_eq!(
        std::fs::read_to_string(agent.workspace.join(".env")).unwrap(),
        "KEY=1\n"
    );
    let read = agent.probe(&["read", ".git/config"]).await;
    assert_eq!(read["content"], "[core]\n", "{read}");
}

fn agent_config(workspace: &Path) -> kernel::AgentConfig {
    kernel::AgentConfig {
        name: "sandboxed".into(),
        task: "run commands".into(),
        llm_provider: "test".into(),
        permission_profile: "full-access".into(),
        priority: kernel::Priority::new(3).unwrap(),
        sandbox_config: Some(process_config(workspace)),
    }
}

async fn run_command_tool(
    kernel: &kernel::AgentKernelImpl,
    agent: uuid::Uuid,
    arguments: &Value,
) -> Result<Value, String> {
    use kernel::resources::ResourceBroker;
    let (prepared, _guard) = kernel
        .tool_registry
        .authorize_and_acquire_call(&kernel.syscall_gate, agent, "run_command", arguments)
        .await
        .map_err(|error| error.to_string())?;
    kernel
        .resource_broker
        .execute(prepared.request)
        .await
        .map_err(|error| error.to_string())
        .and_then(|response| {
            if response.success {
                Ok(response.data)
            } else {
                Err(response.error.unwrap_or_default())
            }
        })
}

/// The whole path a model's tool call takes: syscall gate (with the tool's
/// own approval), resource broker, sandbox manager, launcher.
#[tokio::test]
async fn run_command_runs_confined_through_the_syscall_gate() {
    if !backend("run_command_runs_confined_through_the_syscall_gate") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let kernel = kernel::AgentKernelImpl::new().unwrap();
    kernel.sandbox_manager.configure_process_sandbox(settings());
    let agent = kernel
        .create_agent_full(agent_config(&workspace))
        .await
        .unwrap()
        .id;
    let probe = install_probe(&workspace);
    let arguments = json!({"command": probe, "args": ["write", "via-gate"]});

    let unapproved = run_command_tool(&kernel, agent, &arguments).await;
    assert!(unapproved.unwrap_err().contains("approval"));
    assert!(!workspace.join("via-gate").exists());

    kernel
        .approve_tool_call(
            agent,
            "run_command",
            &arguments,
            kernel::tools::ApprovalPolicy::User,
        )
        .unwrap();
    let result = run_command_tool(&kernel, agent, &arguments).await.unwrap();
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(
        result["sandbox"]["backend"],
        if cfg!(windows) {
            "appcontainer"
        } else {
            "seatbelt"
        }
    );
    assert!(workspace.join("via-gate").exists());
    // The grant was single-use.
    assert!(run_command_tool(&kernel, agent, &arguments).await.is_err());
    // Escalations are refused by these backends.
    let escalated = json!({
        "command": probe,
        "args": ["write", "escalated"],
        "escalation": {"justification": "test", "wants": [{"network_host": "example.org"}]}
    });
    kernel
        .approve_tool_call(
            agent,
            "run_command",
            &escalated,
            kernel::tools::ApprovalPolicy::User,
        )
        .unwrap();
    let refused = run_command_tool(&kernel, agent, &escalated)
        .await
        .unwrap_err();
    assert!(refused.contains("escalation"), "{refused}");
    assert!(!workspace.join("escalated").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_missing_supervisor_fails_closed() {
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let manager = SandboxManagerImpl::new();
    manager.configure_process_sandbox(ProcessSandboxSettings {
        supervisor_path: Some(scratch.0.join("no-such-supervisor")),
        ..Default::default()
    });
    let sandbox = manager
        .create_sandbox(uuid::Uuid::new_v4(), &process_config(&workspace))
        .unwrap();
    let error = manager
        .execute_process(
            sandbox,
            &json!({"command": "/bin/sh", "args": ["-c", "echo ran > ran"]}),
        )
        .await
        .expect_err("no supervisor, no execution");
    assert!(
        error.to_string().contains("process sandbox unavailable"),
        "{error}"
    );
    assert!(!workspace.join("ran").exists());
}

/// The start-up proof itself must not be flaky: every kernel process runs
/// it once and refuses all commands when it fails.
#[cfg(target_os = "macos")]
#[test]
fn the_seatbelt_self_test_passes_every_time() {
    if !backend("the_seatbelt_self_test_passes_every_time") {
        return;
    }
    let supervisor =
        std::fs::canonicalize(env!("CARGO_BIN_EXE_starlings-sandbox-supervisor")).unwrap();
    for round in 0..5 {
        if let Err(reason) = kernel::process_sandbox::seatbelt::self_test(&supervisor) {
            panic!("round {round}: {reason}");
        }
    }
}

#[cfg(windows)]
#[tokio::test]
async fn each_sandbox_has_its_own_appcontainer_without_capabilities() {
    if !backend("each_sandbox_has_its_own_appcontainer_without_capabilities") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let first = Agent::new(&manager, &scratch, "first");
    let second = Agent::new(&manager, &scratch, "second");
    let one = first.probe(&["identity"]).await;
    let two = second.probe(&["identity"]).await;
    println!("identity inside the AppContainer: {one}");
    for identity in [&one, &two] {
        assert_eq!(identity["app_container"], true, "{identity}");
        assert_eq!(identity["capabilities"], 0, "{identity}");
        assert!(
            identity["sid"].as_str().unwrap().starts_with("S-1-15-2-"),
            "{identity}"
        );
    }
    assert_ne!(one["sid"], two["sid"]);
    // The same sandbox keeps its container between commands.
    assert_eq!(first.probe(&["identity"]).await["sid"], one["sid"]);
}

#[cfg(windows)]
fn profile_registered(sid: &str) -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    let name: Vec<u16> = format!(
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings\{sid}"
    )
    .encode_utf16()
    .chain([0])
    .collect();
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: NUL-terminated name; the key is closed when opened.
    unsafe {
        let opened =
            RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, KEY_READ, &mut key) == ERROR_SUCCESS;
        if opened {
            RegCloseKey(key);
        }
        opened
    }
}

#[cfg(windows)]
#[tokio::test]
async fn the_appcontainer_profile_is_deleted_on_teardown() {
    if !backend("the_appcontainer_profile_is_deleted_on_teardown") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let agent = Agent::new(&manager, &scratch, "ws");
    let identity = agent.probe(&["identity"]).await;
    let sid = identity["sid"].as_str().unwrap().to_string();
    assert!(profile_registered(&sid), "{identity}");
    manager.destroy_sandbox(agent.sandbox).unwrap();
    assert!(!profile_registered(&sid), "the profile survived teardown");
}

#[cfg(windows)]
#[tokio::test]
async fn ui_access_is_restricted() {
    use windows_sys::Win32::System::DataExchange::{GlobalDeleteAtom, GlobalFindAtomW};
    if !backend("ui_access_is_restricted") {
        return;
    }
    let scratch = Scratch::new();
    let manager = manager();
    let agent = Agent::new(&manager, &scratch, "ws");
    let direct = |arguments: &[&str]| -> Value {
        let output = std::process::Command::new(PROBE)
            .args(arguments)
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };

    let host_text = format!("starlings-host-{}", uuid::Uuid::new_v4().simple());
    let host = direct(&["clipboard", &host_text]);
    if host["written"] == true {
        let sandboxed = agent.probe(&["clipboard", "starlings-sandboxed"]).await;
        assert_eq!(sandboxed["written"], false, "{sandboxed}");
        assert_ne!(sandboxed["read"], json!(host_text), "{sandboxed}");
    } else {
        println!("SKIP clipboard sub-check: this session has no usable clipboard: {host}");
    }

    let atom = format!("starlings-atom-{}", uuid::Uuid::new_v4().simple());
    let added = agent.probe(&["atom", &atom]).await;
    // SAFETY: NUL-terminated name.
    let found = unsafe { GlobalFindAtomW(wide(&atom).as_ptr()) };
    assert_eq!(
        found, 0,
        "the sandbox reached the global atom table: {added}"
    );
    let control = format!("starlings-atom-{}", uuid::Uuid::new_v4().simple());
    let control_added = direct(&["atom", &control]);
    // SAFETY: as above.
    let control_found = unsafe { GlobalFindAtomW(wide(&control).as_ptr()) };
    if control_found == 0 {
        println!("SKIP atom positive control: {control_added}");
    } else {
        // SAFETY: an atom this test created.
        unsafe { GlobalDeleteAtom(control_found) };
    }

    let host_desktop = direct(&[
        "desktop",
        &format!("starlings-{}", uuid::Uuid::new_v4().simple()),
    ]);
    let desktop = agent
        .probe(&[
            "desktop",
            &format!("starlings-{}", uuid::Uuid::new_v4().simple()),
        ])
        .await;
    assert_eq!(desktop["ok"], false, "{desktop}");
    if host_desktop["ok"] != true {
        println!("SKIP desktop positive control: {host_desktop}");
    }
}

#[cfg(windows)]
#[tokio::test]
async fn cpu_rate_is_capped_at_one_processor() {
    if !backend("cpu_rate_is_capped_at_one_processor") {
        return;
    }
    let processors = std::thread::available_parallelism().map_or(1, |count| count.get());
    if processors < 2 {
        println!("SKIP cpu_rate_is_capped_at_one_processor: one processor");
        return;
    }
    let threads = processors.min(4).to_string();
    let output = std::process::Command::new(PROBE)
        .args(["cpu", "3", &threads])
        .output()
        .unwrap();
    let unconfined: Value = serde_json::from_slice(&output.stdout).unwrap();
    let ratio = |report: &Value| {
        report["cpu_seconds"].as_f64().unwrap() / report["wall_seconds"].as_f64().unwrap()
    };
    if ratio(&unconfined) <= 1.5 {
        // A busy host cannot show the difference; the qualification job runs
        // alone and must not take this branch.
        println!("SKIP cpu_rate_is_capped_at_one_processor: the unconfined control used one processor or less: {unconfined}");
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let confined = parse(
        &launch(
            &workspace,
            &["cpu", "3", &threads],
            ProcessLimits::default(),
        )
        .await
        .unwrap(),
    );
    assert!(
        ratio(&confined) < 1.3,
        "the job used more than one processor: {confined}"
    );
}

/// A kernel that dies mid-command leaves no process behind, and the next
/// one's start-up reconciliation removes what is left of the sandbox.
/// The child process plays the crashing kernel.
#[test]
fn crash_orphan_is_reaped_by_startup_reconciliation() {
    if let Some(directory) = std::env::var_os(CRASH_CHILD) {
        crash_child(Path::new(&directory));
        return;
    }
    if !backend("crash_orphan_is_reaped_by_startup_reconciliation") {
        return;
    }
    let scratch = Scratch::new();
    let workspace = scratch.dir("ws");
    let file = workspace.join("held.json");
    let ready = workspace.join("ready");
    let mut kernel = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_orphan_is_reaped_by_startup_reconciliation",
            "--nocapture",
        ])
        .env(CRASH_CHILD, &workspace)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ready.exists() {
        assert!(
            Instant::now() < deadline,
            "the crashing kernel never ran its command"
        );
        assert!(
            kernel.try_wait().unwrap().is_none(),
            "the crashing kernel exited"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(200));
    let held: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let pids = held_pids(&file);

    #[cfg(target_os = "macos")]
    {
        // The crashing kernel leaked its descriptors, the supervisor's control
        // pipe included, into a process that outlives it: the supervisor is
        // orphaned but never sees the pipe close, so only start-up
        // reconciliation can stop it.
        let supervisor = held["identity"]["ppid"].as_u64().unwrap() as libc::pid_t;
        let holder: libc::pid_t = std::fs::read_to_string(workspace.join("holder.pid"))
            .unwrap()
            .parse()
            .unwrap();
        kernel.kill().unwrap();
        kernel.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !bsd_info(supervisor).is_some_and(|info| info.pbi_ppid == 1) {
            assert!(
                Instant::now() < deadline,
                "the supervisor was not orphaned: {:?}",
                bsd_info(supervisor).map(|info| (info.pbi_ppid, info.pbi_status))
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        for pid in &pids {
            assert!(alive(*pid), "process {pid} died before reconciliation");
        }
        let reaped = kernel::process_sandbox::reconcile_orphans();
        // SAFETY: the holder this test's child forked.
        unsafe { libc::kill(holder, libc::SIGKILL) };
        assert!(
            reaped >= 1,
            "no orphaned supervisor was found; supervisor {supervisor} alive {}",
            alive(supervisor as u64)
        );
        assert!(
            !alive(supervisor as u64),
            "the orphaned supervisor survived"
        );
        for pid in pids {
            assert!(!alive(pid), "process {pid} survived reconciliation");
        }
    }
    #[cfg(windows)]
    {
        let sid = held["identity"]["sid"].as_str().unwrap().to_string();
        kernel.kill().unwrap();
        kernel.wait().unwrap();
        // The job closed with the kernel and took the command with it.
        let deadline = Instant::now() + Duration::from_secs(15);
        while pids.iter().any(|pid| alive(*pid)) {
            assert!(Instant::now() < deadline, "the command outlived its kernel");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            profile_registered(&sid),
            "the crash left no profile to reap"
        );
        let reaped = kernel::process_sandbox::reconcile_orphans();
        assert!(reaped >= 1, "no orphaned profile was found");
        assert!(!profile_registered(&sid), "the orphaned profile survived");
    }
}

/// The crashing kernel: start a command that never ends and wait to be
/// killed.
fn crash_child(workspace: &Path) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let manager = manager();
        let sandbox = manager
            .create_sandbox(uuid::Uuid::new_v4(), &process_config(workspace))
            .unwrap();
        let probe = install_probe(workspace);
        let file = workspace.join("held.json");
        let arguments = json!({"command": probe, "args": ["hold", file.to_str().unwrap(), "300"]});
        let mut call = Box::pin(manager.execute_process(sandbox, &arguments));
        tokio::select! {
            result = &mut call => panic!("the held command ended: {result:?}"),
            () = wait_for(&file) => {}
        }
        #[cfg(target_os = "macos")]
        {
            // SAFETY: the forked child only calls pause(2), which is
            // async-signal-safe, and keeps every inherited descriptor open.
            let holder = unsafe { libc::fork() };
            if holder == 0 {
                loop {
                    // SAFETY: as above.
                    unsafe { libc::pause() };
                }
            }
            std::fs::write(workspace.join("holder.pid"), holder.to_string()).unwrap();
        }
        std::fs::write(workspace.join("ready"), "").unwrap();
        let result = call.await;
        panic!("the held command ended: {result:?}");
    });
}
