//! Computer use: the kernel half of `ResourceType::ComputerUse`.
//!
//! Linux analogue: a virtual console. The kernel gives each agent its own
//! display session, as it multiplexes `/dev/ttyN` consoles onto one machine,
//! and that console is never the operator's own: a call reaches only the
//! display the [`DisplayDriver`] opened for that agent. In production the
//! driver is [`HelperDisplayDriver`]: one `starlings-desktop-helper` per
//! agent, always started by [`HelperLauncher::isolated`] in a fresh isolated
//! session (a private Xvfb display, session bus and runtime directory). The
//! helper itself refuses display operations in any other session.
//!
//! Enforcement points, in the order a call meets them:
//!
//! 1. the syscall gate: `CAP_COMPUTER_USE`, the `computer_use` MAC action
//!    (the default policy denies it), and an exact single-use grant from the
//!    local operator for every call, trusted agents included;
//! 2. the sandbox: the same consumed grant, again for every isolation level;
//! 3. availability: a driver is installed and computer use is enabled;
//! 4. bounds: a point outside the display is refused, never clamped; typed
//!    text is at most [`MAX_TYPE_BYTES`]; a key chord is at most four keys;
//!    a screenshot that is not a PNG of the display, or is larger than
//!    [`MAX_SCREENSHOT_BYTES`], fails closed; every operation has a deadline
//!    ([`OPERATION_DEADLINE`]) after which the session is closed;
//! 5. redaction: screenshot bytes go to the attachment store only; the
//!    result and the audit record carry the size, the digest and the
//!    reference;
//! 6. teardown: a cancelled call, a failed or timed-out operation, an agent
//!    stop or kill, and kernel shutdown close the session and what it
//!    started.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use dashmap::DashMap;
use tokio_util::sync::CancellationToken;

pub use crate::desktop::{DisplayInput, PointerButton};

use crate::browser::outline::bounded_label;
use crate::desktop::helper::HelperLauncher;
use crate::desktop::{DesktopDriver, DesktopSessionMode};
use crate::observability::{AgentAction, ObservabilityEngine};
use crate::resources::{ResourceProvider, ResourceType};
use crate::sandbox::SandboxManager;
use crate::vision::AttachmentStore;
use crate::{AgentId, ResourceError};

/// The one target every computer-use operation names: the calling agent's
/// isolated display.
pub const DISPLAY_TARGET: &str = "computer-use:display";
/// Operations of the computer-use provider.
pub const COMPUTER_USE_OPERATIONS: &[&str] = &[
    "screen_capture",
    "pointer_move",
    "pointer_click",
    "key_press",
    "key_type",
];
/// Most bytes of text one `key_type` call types.
pub const MAX_TYPE_BYTES: usize = 1024;
/// Largest screenshot kept; a larger one fails the call.
pub const MAX_SCREENSHOT_BYTES: usize = crate::vision::MAX_IMAGE_BYTES;
/// Largest display edge, in pixels, a session may report.
pub const MAX_DISPLAY_EDGE: u32 = 4096;
/// Longest one operation may take before the session is closed.
pub const OPERATION_DEADLINE: Duration = Duration::from_secs(10);
/// Longer than the launcher's own start-up bounds, so a launch that fails
/// cleans up after itself rather than being dropped half-way.
const OPEN_DEADLINE: Duration = Duration::from_secs(40);
const CLOSE_DEADLINE: Duration = Duration::from_secs(10);

/// MAC rules that allow the `computer_use` action for the given permission
/// profiles. The default policy denies the action first, so these must be
/// placed before it (`rules = mac_allow_rules(..); rules.extend(defaults)`).
/// Only `full-access` holds `CAP_COMPUTER_USE`.
pub fn mac_allow_rules<'a>(
    profiles: impl IntoIterator<Item = &'a str>,
) -> Vec<crate::mac::PolicyRule> {
    profiles
        .into_iter()
        .map(|profile| crate::mac::PolicyRule {
            subject: format!("profile:{profile}"),
            action: crate::tools::SecurityAction::ComputerUse.as_str().into(),
            object: "*".into(),
            decision: "allow".into(),
        })
        .collect()
}

/// Operator configuration for computer use (`[computer_use]` in
/// `config.toml`). The helper is found as for desktop control (`[desktop]
/// helper`, `STARLINGS_DESKTOP_HELPER`, then beside the executable).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ComputerUseSettings {
    /// Whether agents may use the computer-use tools. Off by default.
    pub enabled: bool,
    /// Permission profiles allowed the `computer_use` MAC action while
    /// computer use is enabled. Their allow rules go ahead of the MAC policy
    /// (inline rules or policy file), whose defaults deny the action. Empty
    /// leaves the decision to the policy. Only `full-access` holds
    /// `CAP_COMPUTER_USE`.
    pub allow_profiles: Vec<String>,
}

impl ComputerUseSettings {
    /// The MAC rules these settings put ahead of the policy.
    pub fn mac_rules(&self) -> Vec<crate::mac::PolicyRule> {
        if !self.enabled {
            return Vec::new();
        }
        mac_allow_rules(self.allow_profiles.iter().map(String::as_str))
    }
}

/// Opens isolated display sessions. An implementation must never return a
/// session on the operator's own display.
#[async_trait::async_trait]
pub trait DisplayDriver: Send + Sync {
    /// Whether sessions can be opened now (the helper exists, the programs
    /// an isolated session needs are installed). The error is shown to the
    /// caller.
    fn availability(&self) -> Result<(), String> {
        Ok(())
    }
    /// Open a new isolated display session for `agent`.
    async fn open(&self, agent: AgentId) -> Result<Box<dyn DisplaySession>, String>;
}

/// One agent's isolated display.
#[async_trait::async_trait]
pub trait DisplaySession: Send + Sync {
    /// Width and height in pixels.
    fn size(&self) -> (u32, u32);
    /// PNG of the whole display.
    async fn capture(&self) -> Result<Vec<u8>, String>;
    /// Pointer or keyboard input at display coordinates.
    async fn input(&self, input: &DisplayInput) -> Result<(), String>;
    /// End the session: its processes exit and its files are removed.
    async fn close(&self);
}

/// The production driver: one `starlings-desktop-helper` per session,
/// started only by [`HelperLauncher::isolated`].
pub struct HelperDisplayDriver {
    executable: Option<PathBuf>,
}

impl HelperDisplayDriver {
    /// A driver for the helper at `executable` (see
    /// [`crate::desktop::DesktopSettings::resolved_helper`]).
    pub fn new(executable: Option<PathBuf>) -> Self {
        Self { executable }
    }
}

struct HelperDisplaySession {
    launcher: HelperLauncher,
    size: (u32, u32),
}

#[async_trait::async_trait]
impl DisplayDriver for HelperDisplayDriver {
    fn availability(&self) -> Result<(), String> {
        if !cfg!(target_os = "linux") {
            return Err(format!(
                "the isolated display backend exists on Linux only, not {}",
                std::env::consts::OS
            ));
        }
        HelperLauncher::isolated(self.executable.clone()).availability(DesktopSessionMode::Isolated)
    }

    async fn open(&self, _agent: AgentId) -> Result<Box<dyn DisplaySession>, String> {
        self.availability()?;
        let launcher = HelperLauncher::isolated(self.executable.clone());
        launcher.start(DesktopSessionMode::Isolated).await?;
        let size = async {
            // The helper must confirm it runs in the isolated session.
            if launcher.helper_info().await.map(|info| info.session)
                != Some(DesktopSessionMode::Isolated)
            {
                return Err("the desktop helper does not report an isolated session".to_string());
            }
            launcher.display_size().await
        }
        .await;
        match size {
            Ok(size) => Ok(Box::new(HelperDisplaySession { launcher, size })),
            Err(error) => {
                launcher.stop().await;
                Err(error)
            }
        }
    }
}

#[async_trait::async_trait]
impl DisplaySession for HelperDisplaySession {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    async fn capture(&self) -> Result<Vec<u8>, String> {
        self.launcher.display_capture().await
    }

    async fn input(&self, input: &DisplayInput) -> Result<(), String> {
        self.launcher.display_input(input).await
    }

    async fn close(&self) {
        self.launcher.stop().await;
    }
}

enum Request {
    Capture,
    Input(DisplayInput),
}

fn unavailable(reason: &str) -> String {
    format!("computer use unavailable: {reason}")
}

fn cancelled() -> String {
    "computer-use operation cancelled; the session was closed".into()
}

/// Validate one call's arguments. Display bounds are checked once the
/// session's size is known.
fn request(operation: &str, parameters: &serde_json::Value) -> Result<Request, String> {
    let coordinate = |name: &str| {
        parameters
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| format!("'{name}' must be a non-negative integer"))
    };
    let text = |name: &str| {
        parameters
            .get(name)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("'{name}' must be a string"))
    };
    Ok(match operation {
        "screen_capture" => Request::Capture,
        "pointer_move" => Request::Input(DisplayInput::Move {
            x: coordinate("x")?,
            y: coordinate("y")?,
        }),
        "pointer_click" => {
            let button = match parameters.get("button") {
                None | Some(serde_json::Value::Null) => PointerButton::Left,
                Some(value) => match value.as_str() {
                    Some("left") => PointerButton::Left,
                    Some("middle") => PointerButton::Middle,
                    Some("right") => PointerButton::Right,
                    _ => return Err("'button' must be left, middle or right".into()),
                },
            };
            Request::Input(DisplayInput::Click {
                x: coordinate("x")?,
                y: coordinate("y")?,
                button,
            })
        }
        "key_press" => Request::Input(DisplayInput::Keys(crate::desktop::normalize_keys(text(
            "keys",
        )?)?)),
        "key_type" => {
            let typed = text("text")?;
            if typed.is_empty()
                || typed.len() > MAX_TYPE_BYTES
                || typed
                    .chars()
                    .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
            {
                return Err(format!(
                    "'text' must be 1 to {MAX_TYPE_BYTES} bytes without control characters"
                ));
            }
            Request::Input(DisplayInput::Text(typed.to_string()))
        }
        other => {
            return Err(format!(
                "unsupported computer-use operation '{}'",
                bounded_label(other, 40)
            ))
        }
    })
}

/// What the audit record says about one input: never the typed text.
fn input_details(input: &DisplayInput) -> String {
    match input {
        DisplayInput::Move { x, y } => format!("x={x} y={y}"),
        DisplayInput::Click { x, y, button } => format!("x={x} y={y} button={button:?}"),
        DisplayInput::Text(text) => format!("bytes={}", text.len()),
        DisplayInput::Keys(keys) => format!("keys={}", keys.join("+")),
    }
}

type Slot = Arc<tokio::sync::Mutex<Option<Arc<dyn DisplaySession>>>>;

/// One isolated display session per agent, and the policy around them.
pub struct ComputerUseManager {
    driver: RwLock<Option<Arc<dyn DisplayDriver>>>,
    enabled: AtomicBool,
    sandbox: Arc<dyn SandboxManager>,
    audit: Arc<dyn ObservabilityEngine>,
    attachments: Arc<AttachmentStore>,
    sessions: DashMap<AgentId, Slot>,
    /// Called whenever availability may have changed, so the tool registry
    /// can stop or start offering the computer-use tools.
    on_change: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl ComputerUseManager {
    /// A manager with no driver and computer use disabled.
    pub fn new(
        sandbox: Arc<dyn SandboxManager>,
        audit: Arc<dyn ObservabilityEngine>,
        attachments: Arc<AttachmentStore>,
    ) -> Arc<Self> {
        Arc::new(Self {
            driver: RwLock::new(None),
            enabled: AtomicBool::new(false),
            sandbox,
            audit,
            attachments,
            sessions: DashMap::new(),
            on_change: std::sync::OnceLock::new(),
        })
    }

    pub(crate) fn set_change_listener(&self, listener: Box<dyn Fn() + Send + Sync>) {
        let _ = self.on_change.set(listener);
    }

    fn changed(&self) {
        if let Some(listener) = self.on_change.get() {
            listener();
        }
    }

    /// Install the display driver (normally a [`HelperDisplayDriver`]).
    pub fn install_driver(&self, driver: Arc<dyn DisplayDriver>) {
        *self
            .driver
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(driver);
        self.changed();
    }

    /// Switch computer use on or off. Off by default.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
        self.changed();
    }

    fn driver(&self) -> Option<Arc<dyn DisplayDriver>> {
        self.driver
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Whether computer use can work: a driver is installed and available
    /// and computer use is enabled. The error is the text a caller sees.
    pub fn availability(&self) -> Result<(), String> {
        let driver = self
            .driver()
            .ok_or_else(|| unavailable("no display driver is installed"))?;
        if !self.enabled.load(Ordering::Acquire) {
            return Err(unavailable("computer use is not enabled"));
        }
        driver.availability().map_err(|reason| unavailable(&reason))
    }

    /// Whether `agent` has an open display session.
    pub fn has_session(&self, agent: AgentId) -> bool {
        // A slot that is locked is opening a session.
        self.sessions
            .get(&agent)
            .is_some_and(|slot| match slot.try_lock() {
                Ok(session) => session.is_some(),
                Err(_) => true,
            })
    }

    fn log(&self, agent: AgentId, operation: &str, details: &str) {
        self.audit.log_action(
            agent,
            AgentAction {
                id: uuid::Uuid::new_v4(),
                action_type: "computer_use".into(),
                description: format!("starlings.computer_use operation={operation} {details}")
                    .trim_end()
                    .to_string(),
                resources_accessed: vec![DISPLAY_TARGET.into()],
                reasoning: None,
                plan_context: None,
                timestamp: chrono::Utc::now(),
            },
        );
    }

    /// `agent`'s session, opened on first use.
    async fn session(&self, agent: AgentId) -> Result<Arc<dyn DisplaySession>, String> {
        let slot = Arc::clone(self.sessions.entry(agent).or_default().value());
        let mut held = slot.lock().await;
        // A close that ran while this call waited removed the slot.
        if !self
            .sessions
            .get(&agent)
            .is_some_and(|current| Arc::ptr_eq(current.value(), &slot))
        {
            return Err(cancelled());
        }
        if let Some(session) = held.as_ref() {
            return Ok(Arc::clone(session));
        }
        let driver = self
            .driver()
            .ok_or_else(|| unavailable("no display driver is installed"))?;
        let session: Arc<dyn DisplaySession> =
            tokio::time::timeout(OPEN_DEADLINE, driver.open(agent))
                .await
                .unwrap_or_else(|_| Err("the isolated display did not start in time".into()))
                .map_err(|reason| unavailable(&bounded_label(&reason, 200)))?
                .into();
        let (width, height) = session.size();
        if width == 0 || height == 0 || width > MAX_DISPLAY_EDGE || height > MAX_DISPLAY_EDGE {
            session.close().await;
            return Err(unavailable("the isolated display reported an invalid size"));
        }
        *held = Some(Arc::clone(&session));
        self.log(
            agent,
            "session_open",
            &format!("width={width} height={height}"),
        );
        Ok(session)
    }

    /// Close `agent`'s session, if it has one: its processes exit and its
    /// files are removed. A call still using it fails.
    pub async fn close_agent(&self, agent: AgentId) {
        let Some((_, slot)) = self.sessions.remove(&agent) else {
            return;
        };
        let session = slot.lock().await.take();
        if let Some(session) = session {
            let _ = tokio::time::timeout(CLOSE_DEADLINE, session.close()).await;
            self.log(agent, "session_close", "");
        }
    }

    /// Close every session (kernel shutdown).
    pub async fn shutdown(&self) {
        let agents: Vec<AgentId> = self.sessions.iter().map(|entry| *entry.key()).collect();
        for agent in agents {
            self.close_agent(agent).await;
        }
    }

    /// Run `work` within [`OPERATION_DEADLINE`], unless `cancel` fires. The
    /// session is closed when `work` fails or times out.
    async fn bounded<T>(
        &self,
        agent: AgentId,
        cancel: &CancellationToken,
        work: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(cancelled()),
            outcome = tokio::time::timeout(OPERATION_DEADLINE, work) => outcome,
        };
        // A session whose driver failed or hung is not reused.
        match outcome {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => {
                self.close_agent(agent).await;
                Err(format!(
                    "{}; the session was closed",
                    bounded_label(&error, 200)
                ))
            }
            Err(_) => {
                self.close_agent(agent).await;
                Err("the computer-use operation timed out; the session was closed".into())
            }
        }
    }

    /// Run one computer-use operation for `agent`. Opening a session is
    /// never abandoned half-way; the operation itself stops when `cancel`
    /// fires.
    pub async fn execute(
        &self,
        agent: AgentId,
        operation: &str,
        parameters: &serde_json::Value,
        cancel: &CancellationToken,
    ) -> Result<serde_json::Value, String> {
        if self.sandbox.get_sandbox_for_agent(agent).is_none() {
            return Err("computer use requires an agent sandbox".into());
        }
        self.availability()?;
        let request = request(operation, parameters)?;
        let session = self.session(agent).await?;
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let (width, height) = session.size();
        let display = serde_json::json!({"width": width, "height": height});
        match request {
            Request::Capture => {
                let png = self.bounded(agent, cancel, session.capture()).await?;
                if png.len() > MAX_SCREENSHOT_BYTES
                    || crate::desktop::png_dimensions(&png) != Some((width, height))
                {
                    return Err(
                        "the screenshot is not a PNG of the display or exceeds the size limit"
                            .into(),
                    );
                }
                let image = self.attachments.put(agent, "image/png", &png)?;
                let sha256 = crate::resources::opaque_identity(&png);
                self.log(
                    agent,
                    operation,
                    &format!(
                        "width={width} height={height} bytes={} sha256={sha256}",
                        png.len()
                    ),
                );
                Ok(serde_json::json!({
                    "display": display,
                    "bytes": png.len(),
                    "sha256": sha256,
                    "media_type": "image/png",
                    "image": {"media_type": image.media_type, "data_ref": image.data_ref},
                    "trust": crate::desktop::UNTRUSTED_SCREEN_CONTENT,
                }))
            }
            Request::Input(input) => {
                if let DisplayInput::Move { x, y } | DisplayInput::Click { x, y, .. } = input {
                    if x >= width || y >= height {
                        return Err(format!(
                            "({x}, {y}) is outside the {width}x{height} display; nothing was sent"
                        ));
                    }
                }
                self.bounded(agent, cancel, session.input(&input)).await?;
                self.log(agent, operation, &input_details(&input));
                Ok(serde_json::json!({"operation": operation, "display": display}))
            }
        }
    }
}

/// `ResourceProvider` for [`ResourceType::ComputerUse`].
pub struct ComputerUseResourceProvider {
    manager: Arc<ComputerUseManager>,
}

impl ComputerUseResourceProvider {
    /// Wrap the kernel's computer-use manager.
    pub fn new(manager: Arc<ComputerUseManager>) -> Self {
        Self { manager }
    }
}

fn request_agent(params: &serde_json::Value) -> Result<AgentId, ResourceError> {
    params
        .get("agent")
        .and_then(serde_json::Value::as_str)
        .and_then(|agent| uuid::Uuid::parse_str(agent).ok())
        .ok_or_else(|| {
            ResourceError::OperationFailed("computer-use request has no agent identity".into())
        })
}

#[async_trait::async_trait]
impl ResourceProvider for ComputerUseResourceProvider {
    fn resource_type(&self) -> ResourceType {
        ResourceType::ComputerUse
    }

    fn supported_operations(&self) -> Vec<String> {
        COMPUTER_USE_OPERATIONS
            .iter()
            .map(|operation| (*operation).to_string())
            .collect()
    }

    fn available(&self) -> bool {
        self.manager.availability().is_ok()
    }

    async fn execute(
        &self,
        operation: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, ResourceError> {
        self.execute_controlled(operation, params, &CancellationToken::new())
            .await
    }

    /// The operation runs in its own task, so a session that is starting is
    /// never dropped half-way. A cancelled call (a revoked grant, an agent
    /// stop or kill, a dropped turn) then closes the agent's session: its
    /// processes exit and its files are removed before this returns (or,
    /// past the broker's drain, after).
    async fn execute_controlled(
        &self,
        operation: &str,
        params: &serde_json::Value,
        cancellation: &CancellationToken,
    ) -> Result<serde_json::Value, ResourceError> {
        let agent = request_agent(params)?;
        let manager = Arc::clone(&self.manager);
        let (operation, params, cancel) =
            (operation.to_string(), params.clone(), cancellation.clone());
        tokio::spawn(async move {
            let result = manager.execute(agent, &operation, &params, &cancel).await;
            if cancel.is_cancelled() {
                manager.close_agent(agent).await;
                return Err(cancelled());
            }
            result
        })
        .await
        .map_err(|_| ResourceError::OperationFailed("computer-use operation failed".into()))?
        .map_err(ResourceError::OperationFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_validated_before_a_session_opens() {
        let input = |operation: &str, parameters: serde_json::Value| {
            request(operation, &parameters).map(|request| match request {
                Request::Capture => None,
                Request::Input(input) => Some(input),
            })
        };
        assert_eq!(
            input("pointer_click", serde_json::json!({"x": 3, "y": 4})).unwrap(),
            Some(DisplayInput::Click {
                x: 3,
                y: 4,
                button: PointerButton::Left
            })
        );
        assert_eq!(
            input("key_press", serde_json::json!({"keys": "Ctrl+S"})).unwrap(),
            Some(DisplayInput::Keys(vec!["ctrl".into(), "s".into()]))
        );
        for (operation, parameters) in [
            ("pointer_move", serde_json::json!({"x": -1, "y": 0})),
            ("pointer_move", serde_json::json!({"x": 1.5, "y": 0})),
            (
                "pointer_move",
                serde_json::json!({"x": 4_294_967_296_u64, "y": 0}),
            ),
            (
                "pointer_click",
                serde_json::json!({"x": 1, "y": 1, "button": 2}),
            ),
            (
                "key_press",
                serde_json::json!({"keys": "ctrl+alt+shift+super+x"}),
            ),
            ("key_type", serde_json::json!({"text": ""})),
            (
                "key_type",
                serde_json::json!({"text": "a".repeat(MAX_TYPE_BYTES + 1)}),
            ),
            ("key_type", serde_json::json!({"text": "a\u{1b}[2J"})),
            ("screen_record", serde_json::json!({})),
        ] {
            assert!(
                input(operation, parameters.clone()).is_err(),
                "{operation} {parameters}"
            );
        }
    }

    #[test]
    fn typed_text_never_reaches_the_audit_details() {
        let details = input_details(&DisplayInput::Text("hunter2".into()));
        assert_eq!(details, "bytes=7");
    }

    #[test]
    fn the_default_policy_denies_computer_use_until_rules_precede_it() {
        let defaults = crate::config::Config::default().mac_rules;
        let mut engine = crate::mac::MacEngine::new(true);
        engine.load_policy(defaults.clone());
        engine.label_agent(1, "profile:full-access".into());
        assert_eq!(
            engine.check(1, "computer_use", DISPLAY_TARGET),
            crate::mac::MacDecision::Deny
        );
        assert_eq!(
            engine.check(1, "desktop", "desktop:seat"),
            crate::mac::MacDecision::Allow
        );
        let mut rules = mac_allow_rules(["full-access"]);
        rules.extend(defaults);
        engine.load_policy(rules);
        assert_eq!(
            engine.check(1, "computer_use", DISPLAY_TARGET),
            crate::mac::MacDecision::Allow
        );
    }

    #[tokio::test]
    async fn the_helper_driver_is_unavailable_without_a_helper_or_off_linux() {
        let driver = HelperDisplayDriver::new(None);
        let reason = driver.availability().unwrap_err();
        let expected = if cfg!(target_os = "linux") {
            "no desktop helper executable"
        } else {
            "Linux only"
        };
        assert!(reason.contains(expected), "{reason}");
        assert!(driver.open(uuid::Uuid::new_v4()).await.is_err());
    }
}
