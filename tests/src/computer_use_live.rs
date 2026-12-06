//! Live Linux qualification of computer use (#334): the real
//! `starlings-desktop-helper` in an isolated session started by
//! `kernel::computer_use::HelperDisplayDriver`, enabled through
//! `[computer_use]` and the CLI's driver wiring.
//!
//! Built only with the `desktop` feature on Linux. It needs the helper
//! binary (`cargo build -p starlings-resources --features desktop`, or
//! `STARLINGS_DESKTOP_HELPER`), `Xvfb`, `dbus-daemon` and the AT-SPI bus and
//! registry (`at-spi2-core`). When one is missing the test prints the reason
//! and returns, unless `STARLINGS_REQUIRE_DESKTOP=1`, which makes it fail.
//! `.github/workflows/computer-use-qualification.yml` runs it.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel::computer_use::ComputerUseSettings;
use kernel::desktop::helper::RUNTIME_DIR_PREFIX;
use kernel::tools::ApprovalPolicy;
use kernel::AgentKernelImpl;
use serde_json::json;

use crate::browser_control::{agent_config, call};

/// Command names (as `/proc/<pid>/comm` truncates them) of everything an
/// isolated session starts.
const SESSION_PROGRAMS: &[&str] = &[
    "Xvfb",
    "dbus-daemon",
    "at-spi-bus-laun",
    "at-spi2-registr",
    "starlings-deskt",
];

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
    })
}

fn helper() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(kernel::desktop::DESKTOP_HELPER_ENV) {
        return Some(PathBuf::from(path)).filter(|path| path.is_file());
    }
    // target/<profile>/deps/integration_tests-… → target/<profile>/
    let profile = std::env::current_exe()
        .ok()?
        .parent()?
        .parent()?
        .to_path_buf();
    Some(profile.join(kernel::desktop::DESKTOP_HELPER_BINARY)).filter(|path| path.is_file())
}

/// Live (not zombie) processes running one of [`SESSION_PROGRAMS`].
fn session_processes() -> BTreeSet<(u32, String)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let name = std::fs::read_to_string(entry.path().join("comm")).ok()?;
            let name = name.trim().to_string();
            let status = std::fs::read_to_string(entry.path().join("status")).ok()?;
            let zombie = status
                .lines()
                .any(|line| line.starts_with("State:") && line.contains('Z'));
            (SESSION_PROGRAMS.contains(&name.as_str()) && !zombie).then_some((pid, name))
        })
        .collect()
}

/// Session runtime directories, X lock files and X sockets.
fn session_files() -> BTreeSet<PathBuf> {
    let listed = |directory: PathBuf| {
        std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    let mut files: BTreeSet<PathBuf> = listed(std::env::temp_dir())
        .into_iter()
        .chain(listed(PathBuf::from("/tmp")))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(RUNTIME_DIR_PREFIX)
                        || (name.starts_with(".X") && name.ends_with("-lock"))
                })
        })
        .collect();
    files.extend(listed(PathBuf::from("/tmp/.X11-unix")));
    files
}

/// Print why the test cannot run, or fail when the run requires it.
fn skip(test: &str, reason: &str) {
    if std::env::var("STARLINGS_REQUIRE_DESKTOP").as_deref() == Ok("1") {
        panic!("{test}: {reason} (STARLINGS_REQUIRE_DESKTOP=1)");
    }
    eprintln!("SKIPPED {test}: {reason}");
}

async fn granted(
    kernel: &AgentKernelImpl,
    agent: uuid::Uuid,
    tool: &str,
    arguments: serde_json::Value,
) -> Result<serde_json::Value, String> {
    kernel
        .approve_peripheral_call(agent, tool, &arguments, ApprovalPolicy::User)
        .map_err(|error| error.to_string())?;
    call(kernel, agent, tool, arguments).await
}

/// Wait until `left` returns nothing, or fail naming what is left.
async fn gone<T: std::fmt::Debug>(what: &str, left: impl Fn() -> Vec<T>) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = left();
        if remaining.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what} left after the kill: {remaining:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn isolated_display_capture_click_type_then_kill_leaves_nothing() {
    const TEST: &str = "isolated_display_capture_click_type_then_kill_leaves_nothing";
    let Some(helper) = helper() else {
        return skip(
            TEST,
            "the helper binary is not built (cargo build -p starlings-resources --features desktop)",
        );
    };
    for program in ["Xvfb", "dbus-daemon"] {
        if !on_path(program) {
            return skip(TEST, &format!("`{program}` is not on PATH"));
        }
    }
    let processes_before = session_processes();
    let files_before = session_files();

    // Enabled the way an operator does: `[computer_use]` in the
    // configuration and the CLI's driver wiring.
    let mut config = kernel::config::Config {
        data_dir: std::env::temp_dir().join(format!("starlings-cu-live-{}", uuid::Uuid::new_v4())),
        ..kernel::config::Config::default()
    };
    config.desktop.helper = Some(helper);
    config.computer_use = ComputerUseSettings {
        enabled: true,
        allow_profiles: vec!["full-access".into()],
    };
    let kernel = Arc::new(AgentKernelImpl::from_config(&config).expect("kernel"));
    starlings_cli::providers::install_computer_use(&kernel, &config);
    kernel
        .computer_use()
        .availability()
        .expect("computer use available");
    let agent = kernel
        .create_agent_full(agent_config("computer-use-live", "full-access"))
        .await
        .expect("agent")
        .id;

    // One capture / click / type cycle on the isolated display.
    let shot = granted(&kernel, agent, "computer_screenshot", json!({}))
        .await
        .expect("capture");
    let width = shot["display"]["width"].as_u64().expect("width");
    let height = shot["display"]["height"].as_u64().expect("height");
    assert!(width > 0 && height > 0, "{shot}");
    assert!(shot["sha256"].as_str().unwrap().starts_with("sha256:"));
    let started: Vec<_> = session_processes()
        .difference(&processes_before)
        .cloned()
        .collect();
    assert!(
        started.iter().any(|(_, name)| name == "Xvfb")
            && started.iter().any(|(_, name)| name == "starlings-deskt"),
        "the session's own display and helper run: {started:?}"
    );
    granted(
        &kernel,
        agent,
        "computer_click",
        json!({"x": width / 2, "y": height / 2}),
    )
    .await
    .expect("click");
    granted(
        &kernel,
        agent,
        "computer_type",
        json!({"text": "starlings"}),
    )
    .await
    .expect("type");
    let outside = granted(&kernel, agent, "computer_move", json!({"x": width, "y": 0}))
        .await
        .unwrap_err();
    assert!(outside.contains("outside"), "{outside}");
    println!(
        "computer_use_live: cycle ok display={width}x{height} screenshot_bytes={} processes_started={}",
        shot["bytes"],
        started.len()
    );

    // Kill the agent while a capture is in flight.
    let looping = {
        let kernel = kernel.clone();
        tokio::spawn(async move {
            loop {
                if let Err(error) = granted(&kernel, agent, "computer_screenshot", json!({})).await
                {
                    return error;
                }
            }
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut in_flight = 0;
    while Instant::now() < deadline {
        in_flight = kernel
            .peripheral_call_state(agent, "computer_screenshot", &json!({}))
            .map(|state| state.active_uses)
            .unwrap_or(0);
        if in_flight > 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    kernel.kill_agent(agent).await.expect("kill");
    let ended = tokio::time::timeout(Duration::from_secs(30), looping)
        .await
        .expect("the capture loop ends after the kill")
        .unwrap();
    println!("computer_use_live: killed with {in_flight} capture(s) in flight; the call ended with: {ended}");

    assert!(!kernel.computer_use().has_session(agent));
    gone("session processes", || {
        session_processes()
            .difference(&processes_before)
            .cloned()
            .collect()
    })
    .await;
    gone("session files", || {
        session_files().difference(&files_before).cloned().collect()
    })
    .await;
    drop(kernel);
    let _ = std::fs::remove_dir_all(&config.data_dir);
    println!("computer_use_live: PASS no session process or file is left");
}
