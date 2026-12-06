//! Computer use (#334) with a fake display driver: the gate, the operator
//! grant on every call, display bounds, teardown and redaction. The isolated
//! session itself is proven by `computer_use_live.rs` (Linux, real helper)
//! and, structurally, by the helper protocol test at the end of this file.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use kernel::computer_use::{DisplayDriver, DisplayInput, DisplaySession};
use kernel::desktop::protocol::{serve, HelperClient, HelperInfo, DISPLAY_REFUSED};
use kernel::desktop::{
    AppWindow, DesktopDriver, DesktopSessionMode, RawInput, Rect, TreeLimits, UiAction, UiNode,
    UiOutline,
};
use kernel::observability::ObservabilityEngine;
use kernel::resources::{ResourceBroker, ResourceType};
use kernel::tools::ApprovalPolicy;
use kernel::{AgentKernelImpl, IsolationLevel, SandboxConfig};
use serde_json::json;

use crate::browser_control::{agent_config, call};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 480;
const SECRET_PIXELS: &str = "SECRET-PIXELS-7731";

/// A PNG header for `width` x `height` followed by a marker that stands for
/// what was on the screen.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend_from_slice(&width.to_be_bytes());
    png.extend_from_slice(&height.to_be_bytes());
    png.extend_from_slice(b"\x08\x02\0\0\0");
    png.extend_from_slice(SECRET_PIXELS.as_bytes());
    png
}

#[derive(Default)]
pub(crate) struct FakeDisplay {
    opened: AtomicUsize,
    closed: AtomicUsize,
    inputs: Mutex<Vec<DisplayInput>>,
    dirs: Mutex<Vec<PathBuf>>,
    screen: Mutex<Vec<u8>>,
    hang: AtomicBool,
    entered: tokio::sync::Notify,
}

struct FakeDriver(Arc<FakeDisplay>);

struct FakeSession {
    display: Arc<FakeDisplay>,
    dir: PathBuf,
}

#[async_trait::async_trait]
impl DisplayDriver for FakeDriver {
    async fn open(&self, _agent: uuid::Uuid) -> Result<Box<dyn DisplaySession>, String> {
        // A session owns a directory, as the real one owns its runtime dir.
        let dir =
            std::env::temp_dir().join(format!("starlings-fake-display-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        self.0.dirs.lock().unwrap().push(dir.clone());
        self.0.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeSession {
            display: self.0.clone(),
            dir,
        }))
    }
}

#[async_trait::async_trait]
impl DisplaySession for FakeSession {
    fn size(&self) -> (u32, u32) {
        (WIDTH, HEIGHT)
    }

    async fn capture(&self) -> Result<Vec<u8>, String> {
        if self.display.hang.load(Ordering::SeqCst) {
            self.display.entered.notify_one();
            std::future::pending::<()>().await;
        }
        Ok(self.display.screen.lock().unwrap().clone())
    }

    async fn input(&self, input: &DisplayInput) -> Result<(), String> {
        self.display.inputs.lock().unwrap().push(input.clone());
        Ok(())
    }

    async fn close(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        self.display.closed.fetch_add(1, Ordering::SeqCst);
    }
}

impl FakeDisplay {
    fn dirs_left(&self) -> usize {
        self.dirs
            .lock()
            .unwrap()
            .iter()
            .filter(|dir| dir.exists())
            .count()
    }
}

/// A kernel whose MAC policy allows computer use for `full-access` (the
/// default policy denies it).
fn kernel_allowing_computer_use() -> AgentKernelImpl {
    let mut rules = kernel::computer_use::mac_allow_rules(["full-access"]);
    rules.extend(kernel::config::Config::default().mac_rules);
    let context = Arc::new(kernel::context::SqliteContextManager::in_memory().unwrap());
    AgentKernelImpl::with_context_manager(
        context,
        &kernel::config::BudgetConfig::default(),
        true,
        &rules,
    )
    .expect("kernel")
}

fn with_display(kernel: &AgentKernelImpl) -> Arc<FakeDisplay> {
    let display = Arc::new(FakeDisplay::default());
    *display.screen.lock().unwrap() = png(WIDTH, HEIGHT);
    kernel.install_computer_use_driver(Arc::new(FakeDriver(display.clone())));
    kernel.set_computer_use_enabled(true);
    display
}

async fn agent(kernel: &AgentKernelImpl, profile: &str, trusted: bool) -> uuid::Uuid {
    let mut config = agent_config("operator-display", profile);
    if trusted {
        config.sandbox_config = Some(SandboxConfig {
            workspace_dir: std::env::temp_dir()
                .join("starlings-computer-use-tests")
                .join(uuid::Uuid::new_v4().to_string()),
            allowed_network_hosts: None,
            max_disk_usage_bytes: None,
            max_memory_bytes: None,
            isolation_level: IsolationLevel::Trusted,
            container_image: None,
        });
    }
    kernel.create_agent_full(config).await.expect("agent").id
}

/// Grant one exact call as the local operator, then make it.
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

#[tokio::test]
async fn the_gate_refuses_before_a_display_opens() {
    let kernel = kernel_allowing_computer_use();
    let display = with_display(&kernel);
    // `standard` has no CAP_COMPUTER_USE: refused even with a grant.
    let standard = agent(&kernel, "standard", false).await;
    let error = granted(&kernel, standard, "computer_screenshot", json!({}))
        .await
        .unwrap_err();
    let missing = format!(
        "missing capability {:#x}",
        kernel::agent_struct::CapabilitySet::CAP_COMPUTER_USE
    );
    assert!(error.contains(&missing), "{error}");

    // The default MAC policy denies computer use even for `full-access`.
    let defaults = AgentKernelImpl::new().unwrap();
    let defaults_display = with_display(&defaults);
    let full = agent(&defaults, "full-access", true).await;
    let error = granted(&defaults, full, "computer_screenshot", json!({}))
        .await
        .unwrap_err();
    assert!(error.to_lowercase().contains("mac"), "{error}");

    assert_eq!(display.opened.load(Ordering::SeqCst), 0);
    assert_eq!(defaults_display.opened.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn every_operation_needs_a_consumed_grant_even_for_a_trusted_agent() {
    let kernel = kernel_allowing_computer_use();
    let display = with_display(&kernel);
    let agent = agent(&kernel, "full-access", true).await;
    for (tool, arguments) in [
        ("computer_screenshot", json!({})),
        ("computer_move", json!({"x": 10, "y": 20})),
        (
            "computer_click",
            json!({"x": 10, "y": 20, "button": "right"}),
        ),
        ("computer_key", json!({"keys": "ctrl+s"})),
        ("computer_type", json!({"text": "hello"})),
    ] {
        assert!(kernel.tool_registry.needs_local_operator_grant(tool));
        let refused = call(&kernel, agent, tool, arguments.clone())
            .await
            .unwrap_err();
        assert!(refused.contains("approval"), "{tool}: {refused}");
        // The conversation approval path cannot grant it.
        let error = kernel
            .approve_tool_call(agent, tool, &arguments, ApprovalPolicy::Administrator)
            .unwrap_err()
            .to_string();
        assert!(error.contains("only the local operator"), "{error}");

        granted(&kernel, agent, tool, arguments.clone())
            .await
            .unwrap_or_else(|error| panic!("{tool}: {error}"));
        // Single use: the same call again is refused.
        let again = call(&kernel, agent, tool, arguments).await.unwrap_err();
        assert!(again.contains("approval"), "{tool}: {again}");
    }
    assert_eq!(display.opened.load(Ordering::SeqCst), 1);
    assert_eq!(
        *display.inputs.lock().unwrap(),
        vec![
            DisplayInput::Move { x: 10, y: 20 },
            DisplayInput::Click {
                x: 10,
                y: 20,
                button: kernel::computer_use::PointerButton::Right
            },
            DisplayInput::Keys(vec!["ctrl".into(), "s".into()]),
            DisplayInput::Text("hello".into()),
        ]
    );
}

#[tokio::test]
async fn out_of_bounds_points_and_oversize_input_fail_closed() {
    let kernel = kernel_allowing_computer_use();
    let display = with_display(&kernel);
    let agent = agent(&kernel, "full-access", false).await;
    for (tool, arguments, expected) in [
        ("computer_click", json!({"x": WIDTH, "y": 0}), "outside"),
        ("computer_move", json!({"x": 0, "y": HEIGHT + 5}), "outside"),
        ("computer_move", json!({"x": -1, "y": 0}), "non-negative"),
        (
            "computer_type",
            json!({"text": "a".repeat(kernel::computer_use::MAX_TYPE_BYTES + 1)}),
            "bytes",
        ),
        (
            "computer_key",
            json!({"keys": "ctrl+alt+shift+super+x"}),
            "key chord",
        ),
    ] {
        let error = granted(&kernel, agent, tool, arguments).await.unwrap_err();
        assert!(error.contains(expected), "{tool}: {error}");
    }
    assert!(display.inputs.lock().unwrap().is_empty());

    // A screenshot that is too large, of the wrong size, or not a PNG.
    for screen in [
        png(WIDTH, HEIGHT)
            .into_iter()
            .chain(std::iter::repeat_n(
                0,
                kernel::computer_use::MAX_SCREENSHOT_BYTES,
            ))
            .collect(),
        png(WIDTH + 1, HEIGHT),
        b"GIF89a".to_vec(),
    ] {
        *display.screen.lock().unwrap() = screen;
        let error = granted(&kernel, agent, "computer_screenshot", json!({}))
            .await
            .unwrap_err();
        assert!(error.contains("not a PNG of the display"), "{error}");
    }
}

#[tokio::test]
async fn a_revoked_call_a_stop_and_a_kill_each_close_the_session() {
    let kernel = Arc::new(kernel_allowing_computer_use());
    let display = with_display(&kernel);

    // A revoked grant cancels the call in flight and closes the session.
    let first = agent(&kernel, "full-access", true).await;
    display.hang.store(true, Ordering::SeqCst);
    kernel
        .approve_peripheral_call(
            first,
            "computer_screenshot",
            &json!({}),
            ApprovalPolicy::User,
        )
        .unwrap();
    let in_flight = {
        let kernel = kernel.clone();
        tokio::spawn(async move { call(&kernel, first, "computer_screenshot", json!({})).await })
    };
    display.entered.notified().await;
    let revoked = kernel
        .revoke_peripheral_call(first, "computer_screenshot", &json!({}))
        .unwrap();
    assert_eq!(revoked.active_uses_cancelled, 1);
    let error = in_flight.await.unwrap().unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
    assert_eq!(display.closed.load(Ordering::SeqCst), 1);
    assert!(!kernel.computer_use().has_session(first));
    display.hang.store(false, Ordering::SeqCst);

    // A stop closes an idle session.
    granted(&kernel, first, "computer_move", json!({"x": 1, "y": 1}))
        .await
        .unwrap();
    assert!(kernel.computer_use().has_session(first));
    kernel.stop_agent(first).await.unwrap();
    assert_eq!(display.closed.load(Ordering::SeqCst), 2);
    assert!(!kernel.computer_use().has_session(first));

    // A kill closes the session of a call in flight.
    let second = agent(&kernel, "full-access", false).await;
    display.hang.store(true, Ordering::SeqCst);
    kernel
        .approve_peripheral_call(
            second,
            "computer_screenshot",
            &json!({}),
            ApprovalPolicy::User,
        )
        .unwrap();
    let in_flight = {
        let kernel = kernel.clone();
        tokio::spawn(async move { call(&kernel, second, "computer_screenshot", json!({})).await })
    };
    display.entered.notified().await;
    kernel.kill_agent(second).await.unwrap();
    assert!(in_flight.await.unwrap().is_err());
    assert_eq!(display.closed.load(Ordering::SeqCst), 3);
    assert!(!kernel.computer_use().has_session(second));

    assert_eq!(display.opened.load(Ordering::SeqCst), 3);
    assert_eq!(display.dirs_left(), 0);
}

/// Captures every log line written while it is the default subscriber.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn screenshot_bytes_never_reach_results_errors_audit_or_logs() {
    use base64::Engine;
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer({
            let captured = captured.clone();
            move || captured.clone()
        })
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let kernel = kernel_allowing_computer_use();
    let display = with_display(&kernel);
    let agent = agent(&kernel, "full-access", false).await;
    let shot = granted(&kernel, agent, "computer_screenshot", json!({}))
        .await
        .unwrap();
    let screen = png(WIDTH, HEIGHT);
    assert_eq!(shot["display"], json!({"width": WIDTH, "height": HEIGHT}));
    assert_eq!(shot["bytes"], screen.len());
    let data_ref = shot["image"]["data_ref"].as_str().unwrap();
    assert_eq!(shot["sha256"], data_ref);
    // The bytes are in the attachment store, owned by the agent.
    assert!(kernel.attachments().owns(agent, data_ref));
    assert_eq!(kernel.attachments().resolve(data_ref).unwrap(), screen);

    // A refused screenshot's error carries none of it either.
    *display.screen.lock().unwrap() = png(WIDTH + 1, HEIGHT);
    let error = granted(&kernel, agent, "computer_screenshot", json!({}))
        .await
        .unwrap_err();

    let audit = format!("{:?}", kernel.observability.get_activity_log(agent, None));
    assert!(audit.contains(data_ref), "the audit names the digest");
    let logs = String::from_utf8_lossy(&captured.0.lock().unwrap()).into_owned();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&screen);
    for (surface, text) in [
        ("result", shot.to_string()),
        ("error", error),
        ("audit", audit),
        ("logs", logs),
    ] {
        assert!(!text.contains(SECRET_PIXELS), "screen bytes in {surface}");
        assert!(!text.contains(&encoded[8..]), "encoded screen in {surface}");
    }
}

#[tokio::test]
async fn discovery_and_the_offered_tools_follow_availability() {
    let kernel = kernel_allowing_computer_use();
    let agent = agent(&kernel, "full-access", false).await;
    let discovered = |kernel: &AgentKernelImpl| {
        kernel
            .resource_broker
            .list_capabilities()
            .iter()
            .any(|capability| capability.resource_type == ResourceType::ComputerUse)
    };
    let offered_names = || async {
        kernel
            .tool_registry
            .offered_definitions_for_agent(&kernel.syscall_gate, agent)
            .await
            .into_iter()
            .map(|definition| definition.name)
            .filter(|name| name.starts_with("computer_"))
            .count()
    };
    assert!(!discovered(&kernel));
    assert_eq!(offered_names().await, 0);

    let display = with_display(&kernel);
    assert!(discovered(&kernel));
    assert_eq!(
        offered_names().await,
        kernel::tools::COMPUTER_USE_TOOL_NAMES.len()
    );

    kernel.set_computer_use_enabled(false);
    assert!(!discovered(&kernel));
    assert_eq!(offered_names().await, 0);
    let error = granted(&kernel, agent, "computer_screenshot", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("not enabled"), "{error}");
    assert_eq!(display.opened.load(Ordering::SeqCst), 0);
}

/// A desktop driver that serves only the display-level operations and
/// records each one it is asked for.
#[derive(Default)]
struct DisplayOnly(Mutex<Vec<String>>);

#[async_trait::async_trait]
impl DesktopDriver for DisplayOnly {
    async fn apps(&self) -> Result<Vec<AppWindow>, String> {
        Err("unused".into())
    }
    async fn tree(&self, _window: &str, _limits: TreeLimits) -> Result<UiOutline, String> {
        Err("unused".into())
    }
    async fn node(&self, _window: &str, _node: u64) -> Result<UiNode, String> {
        Err("unused".into())
    }
    async fn act(&self, _window: &str, _node: u64, _action: &UiAction) -> Result<(), String> {
        Err("unused".into())
    }
    async fn read(&self, _window: &str, _node: u64, _max: usize) -> Result<String, String> {
        Err("unused".into())
    }
    async fn screenshot(&self, _window: &str, _region: Option<Rect>) -> Result<Vec<u8>, String> {
        Err("unused".into())
    }
    async fn focus_window(&self, _window: &str) -> Result<(), String> {
        Err("unused".into())
    }
    async fn raw_input(&self, _window: &str, _input: &RawInput) -> Result<(), String> {
        Err("unused".into())
    }
    async fn stop(&self) {}
    async fn display_size(&self) -> Result<(u32, u32), String> {
        self.0.lock().unwrap().push("size".into());
        Ok((WIDTH, HEIGHT))
    }
    async fn display_capture(&self) -> Result<Vec<u8>, String> {
        self.0.lock().unwrap().push("capture".into());
        Ok(png(WIDTH, HEIGHT))
    }
    async fn display_input(&self, input: &DisplayInput) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("{input:?}"));
        Ok(())
    }
}

/// The helper end of the protocol refuses every display operation unless it
/// was started in an isolated session, so no request can reach a display
/// server the launcher did not start for it.
#[tokio::test]
async fn the_helper_serves_display_operations_only_in_an_isolated_session() {
    for session in [DesktopSessionMode::Current, DesktopSessionMode::Isolated] {
        let driver = Arc::new(DisplayOnly::default());
        let (kernel_end, helper_end) = tokio::io::duplex(1 << 16);
        let (helper_read, helper_write) = tokio::io::split(helper_end);
        let served = {
            let driver: Arc<dyn DesktopDriver> = driver.clone();
            tokio::spawn(async move {
                serve(
                    driver,
                    helper_read,
                    helper_write,
                    "token",
                    HelperInfo {
                        backend: "fake".into(),
                        platform: "test".into(),
                        session,
                    },
                )
                .await
            })
        };
        let (kernel_read, kernel_write) = tokio::io::split(kernel_end);
        let client = HelperClient::connect(kernel_read, kernel_write, "token")
            .await
            .expect("handshake");
        assert_eq!(client.info().session, session);
        let outcomes = [
            client.display_size().await.map(|_| ()),
            client.display_capture().await.map(|_| ()),
            client.display_input(&DisplayInput::Text("x".into())).await,
        ];
        if session == DesktopSessionMode::Isolated {
            assert!(outcomes.iter().all(Result::is_ok), "{outcomes:?}");
            assert_eq!(driver.0.lock().unwrap().len(), 3);
        } else {
            for outcome in outcomes {
                assert_eq!(outcome.unwrap_err(), DISPLAY_REFUSED);
            }
            assert!(driver.0.lock().unwrap().is_empty());
        }
        client.close();
        served.abort();
    }
}
