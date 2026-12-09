//! Chromium driver for the kernel's browser subsystem, over the DevTools
//! protocol (CDP).
//!
//! This is the low-level half of browser control: it starts a Chromium the
//! operator already has (it never downloads one), routes all of its traffic
//! through the kernel's egress proxy, and performs operations on elements
//! named by backend DOM node id. Everything that is policy — which hosts are
//! reachable, how an action is classified, whether it needs an approval —
//! lives in `kernel::browser`.
//!
//! Protocol messages are sent as raw JSON rather than through generated
//! types, so a newer Chromium that adds fields or enum values does not break
//! decoding.
//!
//! Iframes, same-process and out-of-process, are part of the page: see
//! [`frames`].

mod frames;

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::browser_js::{FACTS_FUNCTION, TEXT_FUNCTION};
use base64::Engine;
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::browser_protocol::page::{
    EventJavascriptDialogClosed, EventJavascriptDialogOpening,
};
use chromiumoxide::types::MethodId;
use chromiumoxide::{Command, Method, Page};
use frames::{FrameInfo, FrameLink};
use futures::StreamExt;
use kernel::browser::{
    AxNode, BrowserConnect, BrowserDriver, BrowserLaunch, BrowserPage, ElementFacts, LiveElement,
    LoginFill, PageDialog, PageFrame, PageLocation,
};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const LOAD_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_SCREENSHOT_BYTES: usize = 8 * 1024 * 1024;
const OBJECT_GROUP: &str = "starlings";

/// One CDP command with untyped parameters and result.
#[derive(Debug, Clone)]
struct RawCommand {
    method: Cow<'static, str>,
    params: Value,
}

impl serde::Serialize for RawCommand {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.params.serialize(serializer)
    }
}

impl Method for RawCommand {
    fn identifier(&self) -> MethodId {
        self.method.clone()
    }
}

impl Command for RawCommand {
    type Response = Value;
}

const CLICK_FUNCTION: &str = r#"function() {
  if (this.scrollIntoView) this.scrollIntoView({block: 'center', inline: 'center'});
  // Keep the navigation in the one tab the kernel watches.
  if ((this.tagName === 'A' || this.tagName === 'AREA') && this.target && this.target !== '_self') {
    this.target = '_self';
  }
  if (this.form && this.form.target && this.form.target !== '_self') this.form.target = '_self';
  this.click();
}"#;

const FOCUS_FUNCTION: &str = r#"function(selectAll) {
  if (this.scrollIntoView) this.scrollIntoView({block: 'center', inline: 'center'});
  this.focus();
  if (!selectAll) return;
  if (typeof this.select === 'function') { this.select(); }
  else if (this.isContentEditable) {
    const range = document.createRange();
    range.selectNodeContents(this);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
  }
}"#;

const SCROLL_FUNCTION: &str = r#"function() {
  if (this.scrollIntoView) this.scrollIntoView({block: 'center', inline: 'center'});
}"#;

const CLEAR_FUNCTION: &str = r#"function() {
  if ('value' in this) { this.value = ''; } else if (this.isContentEditable) { this.textContent = ''; }
  this.dispatchEvent(new Event('input', {bubbles: true}));
  this.dispatchEvent(new Event('change', {bubbles: true}));
}"#;

const SUBMIT_FUNCTION: &str = r#"function() {
  const form = this.form || (this.closest ? this.closest('form') : null);
  if (!form) return false;
  if (form.target && form.target !== '_self') form.target = '_self';
  if (typeof form.requestSubmit === 'function') form.requestSubmit(); else form.submit();
  return true;
}"#;

const SELECT_FUNCTION: &str = r#"function(wanted) {
  if ((this.tagName || '').toLowerCase() !== 'select') throw new Error('not a select element');
  const options = Array.from(this.options);
  const option = options.find(o => o.value === wanted) ||
    options.find(o => (o.label || o.text || '').trim() === wanted.trim());
  if (!option) throw new Error('no such option');
  if (option.disabled) throw new Error('option is disabled');
  this.value = option.value;
  this.dispatchEvent(new Event('input', {bubbles: true}));
  this.dispatchEvent(new Event('change', {bubbles: true}));
  return (option.label || option.text || '').trim().slice(0, 200);
}"#;

/// Starts Chromium processes for the kernel's browser subsystem.
#[derive(Debug, Default, Clone, Copy)]
pub struct ChromiumDriver;

impl ChromiumDriver {
    /// A driver ready to be installed with
    /// `AgentKernelImpl::install_browser_driver`.
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl BrowserDriver for ChromiumDriver {
    async fn launch(&self, launch: BrowserLaunch) -> Result<Arc<dyn BrowserPage>, String> {
        match launch.connect {
            Some(BrowserConnect::Cdp { ws_url }) => return connect(&ws_url).await,
            Some(BrowserConnect::Rest { endpoint, api_key }) => {
                return crate::camofox::open(&endpoint, api_key).await
            }
            None => {}
        }
        let mut builder = BrowserConfig::builder()
            .new_headless_mode()
            .respect_https_errors()
            .disable_cache()
            .chrome_executable(&launch.executable)
            .user_data_dir(&launch.profile_dir)
            .window_size(1280, 900)
            .launch_timeout(LAUNCH_TIMEOUT)
            .request_timeout(COMMAND_TIMEOUT)
            .args([
                // Every request — loopback included — goes through the
                // kernel's egress proxy; nothing may bypass it.
                format!("--proxy-server=http://{}", launch.proxy),
                "--proxy-bypass-list=<-loopback>".to_string(),
                // No name resolution in the browser: the proxy resolves and
                // pins addresses itself.
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1".to_string(),
                // Transports that would not use the HTTP proxy.
                "--disable-quic".to_string(),
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string(),
                "--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string(),
                "--disable-component-update".to_string(),
                "--disable-domain-reliability".to_string(),
                // Not `OptimizationHints`: with it disabled, Chrome 151 stops
                // answering the page session once a document has loaded. The
                // proxy refuses the hint service's host like any other.
                "--disable-features=AutofillServerCommunication,MediaRouter,DnsOverHttps,Translate"
                    .to_string(),
                "--disable-notifications".to_string(),
                "--disable-search-engine-choice-screen".to_string(),
                "--no-service-autorun".to_string(),
                "--no-default-browser-check".to_string(),
            ]);
        if launch.no_sandbox {
            builder = builder.no_sandbox();
        }
        let config = builder
            .build()
            .map_err(|_| "browser configuration failed".to_string())?;
        let (mut browser, mut handler) =
            tokio::time::timeout(LAUNCH_TIMEOUT, Browser::launch(config))
                .await
                .map_err(|_| "browser launch timed out".to_string())?
                .map_err(|_| "browser failed to start".to_string())?;
        // Keep draining on decode errors: a newer Chromium may send events
        // this protocol version does not know.
        let handler = tokio::spawn(async move { while handler.next().await.is_some() {} });

        let opened = async {
            let deny_downloads = RawCommand {
                method: Cow::Borrowed("Browser.setDownloadBehavior"),
                params: json!({"behavior": "deny"}),
            };
            tokio::time::timeout(COMMAND_TIMEOUT, browser.execute(deny_downloads))
                .await
                .map_err(|_| "browser download policy timed out".to_string())?
                .map_err(|_| "browser download policy failed".to_string())?;
            tokio::time::timeout(COMMAND_TIMEOUT, browser.new_page("about:blank"))
                .await
                .map_err(|_| "browser page creation timed out".to_string())?
                .map_err(|_| "browser page creation failed".to_string())
        }
        .await;
        match opened {
            Ok(page) => {
                let ws_url = browser.websocket_address().clone();
                Ok(Arc::new(
                    ChromiumPage::new(browser, page, handler, true, &ws_url).await,
                ))
            }
            Err(error) => {
                shutdown(&mut browser).await;
                handler.abort();
                Err(error)
            }
        }
    }
}

/// Attach to a browser that already runs. The kernel works in a tab of its
/// own and closes only that tab: the browser stays up.
async fn connect(ws_url: &str) -> Result<Arc<dyn BrowserPage>, String> {
    let (browser, mut handler) = tokio::time::timeout(LAUNCH_TIMEOUT, Browser::connect(ws_url))
        .await
        .map_err(|_| "connecting to the browser timed out".to_string())?
        // The address may carry a session credential: never quote it.
        .map_err(|_| "the browser's DevTools address refused the connection".to_string())?;
    let handler = tokio::spawn(async move { while handler.next().await.is_some() {} });
    match tokio::time::timeout(COMMAND_TIMEOUT, browser.new_page("about:blank")).await {
        Ok(Ok(page)) => Ok(Arc::new(
            ChromiumPage::new(browser, page, handler, false, ws_url).await,
        )),
        _ => {
            handler.abort();
            Err("the browser did not open a tab".into())
        }
    }
}

async fn shutdown(browser: &mut Browser) {
    let closed = tokio::time::timeout(SHUTDOWN_TIMEOUT, browser.close()).await;
    if !matches!(closed, Ok(Ok(_))) {
        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, browser.kill()).await;
    }
    let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, browser.wait()).await;
}

struct ChromiumPage {
    browser: Mutex<Option<Browser>>,
    page: Page,
    handler: JoinHandle<()>,
    /// Whether the kernel started the browser (and so closes it) rather than
    /// attaching to one that runs on.
    owned: bool,
    dialog: Arc<std::sync::Mutex<Option<PageDialog>>>,
    dialog_watch: Option<JoinHandle<()>>,
    /// Sessions of the page's out-of-process iframes; `None` when the
    /// browser's DevTools address cannot be reached a second time.
    link: Option<FrameLink>,
}

impl Drop for ChromiumPage {
    fn drop(&mut self) {
        self.handler.abort();
        if let Some(watch) = &self.dialog_watch {
            watch.abort();
        }
    }
}

fn dialog_slot(
    slot: &std::sync::Mutex<Option<PageDialog>>,
) -> std::sync::MutexGuard<'_, Option<PageDialog>> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Finds the login form of the main document and focuses one of its fields:
/// `user` or `password`. Returns whether the field exists.
const LOGIN_FOCUS_FUNCTION: &str = r#"(field) => {
  const visible = el => !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
  const passwords = Array.from(document.querySelectorAll('input[type=password]')).filter(visible);
  const password = passwords[0];
  const scope = (password && password.form) || document;
  const users = Array.from(scope.querySelectorAll('input')).filter(el => visible(el) && (
    /username|email/.test((el.getAttribute('autocomplete') || '').toLowerCase()) ||
    ['email', 'text', 'tel'].includes((el.getAttribute('type') || 'text').toLowerCase())));
  const target = field === 'password' ? password :
    (password ? users.filter(el => el.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING).pop() : null) || users[0];
  if (!target) return false;
  target.scrollIntoView({block: 'center'});
  target.focus();
  if (typeof target.select === 'function') target.select();
  return true;
}"#;

/// Submits the form of the focused login field.
const LOGIN_SUBMIT_FUNCTION: &str = r#"() => {
  const field = document.activeElement;
  const form = field && field.form;
  if (!form) return false;
  if (form.target && form.target !== '_self') form.target = '_self';
  if (typeof form.requestSubmit === 'function') form.requestSubmit(); else form.submit();
  return true;
}"#;

/// A DevTools method name: `Domain.method`.
fn valid_method(method: &str) -> bool {
    let mut parts = method.split('.');
    let valid = |part: Option<&str>| {
        part.is_some_and(|part| {
            !part.is_empty() && part.len() <= 64 && part.chars().all(|c| c.is_ascii_alphanumeric())
        })
    };
    valid(parts.next()) && valid(parts.next()) && parts.next().is_none()
}

impl ChromiumPage {
    async fn new(
        browser: Browser,
        page: Page,
        handler: JoinHandle<()>,
        owned: bool,
        ws_url: &str,
    ) -> Self {
        let link = FrameLink::connect(ws_url, page.target_id().as_ref())
            .await
            .ok();
        let dialog = Arc::new(std::sync::Mutex::new(None));
        let opening = page.event_listener::<EventJavascriptDialogOpening>().await;
        let closed = page.event_listener::<EventJavascriptDialogClosed>().await;
        let dialog_watch = match (opening, closed) {
            (Ok(mut opening), Ok(mut closed)) => {
                let slot = Arc::clone(&dialog);
                Some(tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            Some(event) = opening.next() => {
                                *dialog_slot(&slot) = Some(PageDialog {
                                    kind: event.r#type.as_ref().to_string(),
                                    message: event.message.chars().take(2000).collect(),
                                    default_prompt: event.default_prompt.clone().unwrap_or_default(),
                                });
                            }
                            Some(_) = closed.next() => *dialog_slot(&slot) = None,
                            else => break,
                        }
                    }
                }))
            }
            _ => None,
        };
        Self {
            browser: Mutex::new(Some(browser)),
            page,
            handler,
            owned,
            dialog,
            dialog_watch,
            link,
        }
    }

    async fn command(&self, method: &'static str, params: Value) -> Result<Value, String> {
        self.command_within(None, Cow::Borrowed(method), params, COMMAND_TIMEOUT)
            .await
    }

    /// `method` on `session` (the page's own when `None`).
    async fn command_on(
        &self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> Result<Value, String> {
        self.command_within(session, Cow::Borrowed(method), params, COMMAND_TIMEOUT)
            .await
    }

    async fn command_within(
        &self,
        session: Option<&str>,
        method: Cow<'static, str>,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if let Some(session) = session {
            let link = self.link.as_ref().ok_or("the frame is not reachable")?;
            return link.call(Some(session), &method, params, timeout).await;
        }
        let response = tokio::time::timeout(
            timeout,
            self.page.execute(RawCommand {
                method: method.clone(),
                params,
            }),
        )
        .await
        .map_err(|_| format!("browser command {method} timed out"))?
        // Protocol errors can quote page content; report only the method.
        .map_err(|_| format!("browser command {method} failed"))?;
        Ok(response.result)
    }

    async fn evaluate(&self, expression: &str) -> Result<Value, String> {
        let result = self
            .command(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true}),
            )
            .await?;
        if result.get("exceptionDetails").is_some() {
            return Err("page script failed".into());
        }
        Ok(result["result"]["value"].clone())
    }

    /// Call `function` with the element as `this`.
    async fn call_on(
        &self,
        node: i64,
        function: &str,
        arguments: Vec<Value>,
        user_gesture: bool,
    ) -> Result<Value, String> {
        let (session, node) = self.node_session(node)?;
        let session = session.as_deref();
        let resolved = self
            .command_on(
                session,
                "DOM.resolveNode",
                json!({"backendNodeId": node, "objectGroup": OBJECT_GROUP}),
            )
            .await
            .map_err(|_| "the element no longer exists".to_string())?;
        let object_id = resolved["object"]["objectId"]
            .as_str()
            .ok_or_else(|| "the element no longer exists".to_string())?
            .to_string();
        let result = self
            .command_on(
                session,
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object_id,
                    "functionDeclaration": function,
                    "arguments": arguments.into_iter().map(|value| json!({"value": value})).collect::<Vec<_>>(),
                    "returnByValue": true,
                    "userGesture": user_gesture,
                }),
            )
            .await;
        let _ = self
            .command_on(
                session,
                "Runtime.releaseObjectGroup",
                json!({"objectGroup": OBJECT_GROUP}),
            )
            .await;
        let result = result?;
        if let Some(details) = result.get("exceptionDetails") {
            let reason = details["exception"]["description"]
                .as_str()
                .and_then(|description| description.lines().next())
                .unwrap_or("page script failed");
            return Err(reason.chars().take(120).collect());
        }
        Ok(result["result"]["value"].clone())
    }

    /// The session (`None`: the page's own) and backend node id of `node`.
    fn node_session(&self, node: i64) -> Result<(Option<String>, i64), String> {
        match frames::decode(node) {
            (0, backend) => Ok((None, backend)),
            (index, backend) => self
                .link
                .as_ref()
                .and_then(|link| link.session_at(index))
                .map(|session| (Some(session), backend))
                .ok_or_else(|| "the element no longer exists".to_string()),
        }
    }

    /// Node prefix of a frame's session.
    fn session_index(&self, session: Option<&str>) -> Option<usize> {
        match session {
            None => Some(0),
            Some(session) => self.link.as_ref()?.index_of(session),
        }
    }

    /// Every frame of the page but the main one, with its session.
    async fn frame_infos(&self) -> Result<Vec<FrameInfo>, String> {
        let main = self.command("Page.getFrameTree", json!({})).await?;
        let mut children = Vec::new();
        if let Some(link) = &self.link {
            for (session, _) in link.children().into_iter().take(frames::MAX_FRAMES) {
                if let Ok(tree) = link
                    .call(
                        Some(&session),
                        "Page.getFrameTree",
                        json!({}),
                        COMMAND_TIMEOUT,
                    )
                    .await
                {
                    children.push((session, tree["frameTree"].clone()));
                }
            }
        }
        Ok(frames::merge(&main["frameTree"], &children))
    }

    /// Session of the frame that holds `info`'s `<iframe>` element.
    fn parent_session(info: &FrameInfo, infos: &[FrameInfo]) -> Option<String> {
        let parent = info.frame.parent.as_ref()?;
        infos
            .iter()
            .find(|known| &known.frame.id == parent)
            .and_then(|known| known.session.clone())
    }

    /// Node id of `info`'s `<iframe>` element.
    async fn frame_owner(&self, info: &FrameInfo, infos: &[FrameInfo]) -> Option<i64> {
        let session = Self::parent_session(info, infos);
        let owner = self
            .command_on(
                session.as_deref(),
                "DOM.getFrameOwner",
                json!({"frameId": info.frame.id}),
            )
            .await
            .ok()?;
        Some(frames::encode(
            self.session_index(session.as_deref())?,
            owner["backendNodeId"].as_i64()?,
        ))
    }

    /// Session and isolated world of `frame`, where frame-scoped text reads
    /// and scripts run.
    async fn frame_world(&self, frame: &str) -> Result<(Option<String>, i64), String> {
        let info = self
            .frame_infos()
            .await?
            .into_iter()
            .find(|info| info.frame.id == frame)
            .ok_or("the frame is no longer part of the page")?;
        let world = self
            .command_on(
                info.session.as_deref(),
                "Page.createIsolatedWorld",
                json!({"frameId": frame, "worldName": "starlings"}),
            )
            .await?;
        let context = world["executionContextId"]
            .as_i64()
            .ok_or("the frame has no document")?;
        Ok((info.session, context))
    }

    /// Offset of an out-of-process frame's viewport in the page's viewport.
    async fn frame_offset(&self, mut session: Option<String>) -> Result<(f64, f64), String> {
        let (mut dx, mut dy) = (0.0, 0.0);
        let infos = if session.is_some() {
            self.frame_infos().await?
        } else {
            Vec::new()
        };
        for _ in 0..frames::MAX_FRAMES {
            let Some(current) = session.take() else { break };
            let info = infos
                .iter()
                .find(|info| {
                    info.session.as_deref() == Some(current.as_str()) && {
                        let parent = Self::parent_session(info, &infos);
                        parent.as_deref() != Some(current.as_str())
                    }
                })
                .ok_or("the element is not visible")?;
            let owner = self
                .frame_owner(info, &infos)
                .await
                .ok_or("the element is not visible")?;
            let (parent, backend) = self.node_session(owner)?;
            let model = self
                .command_on(
                    parent.as_deref(),
                    "DOM.getBoxModel",
                    json!({"backendNodeId": backend}),
                )
                .await
                .map_err(|_| "the element is not visible".to_string())?;
            let quad = quad_of(&model["model"]["content"])?;
            dx += quad[0];
            dy += quad[1];
            session = parent;
        }
        Ok((dx, dy))
    }

    async fn evaluate_in(
        &self,
        session: Option<&str>,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let result = self
            .command_within(session, Cow::Borrowed("Runtime.evaluate"), params, timeout)
            .await?;
        if let Some(details) = result.get("exceptionDetails") {
            let reason = details["exception"]["description"]
                .as_str()
                .or_else(|| details["text"].as_str())
                .unwrap_or("script failed");
            return Err(format!(
                "script failed: {}",
                reason.chars().take(500).collect::<String>()
            ));
        }
        Ok(result["result"]["value"].clone())
    }

    /// Wait for an in-flight navigation, if any, to finish loading.
    async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let started = Instant::now();
        while started.elapsed() < LOAD_TIMEOUT {
            if let Ok(Value::String(state)) = self.evaluate("document.readyState").await {
                if state == "complete" {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn key(&self, key: &str) -> Result<(), String> {
        let (code, virtual_key, text) = match key {
            "Enter" => ("Enter", 13, Some("\r")),
            "Space" => ("Space", 32, Some(" ")),
            "Tab" => ("Tab", 9, None),
            "Escape" => ("Escape", 27, None),
            "Backspace" => ("Backspace", 8, None),
            "Delete" => ("Delete", 46, None),
            "ArrowUp" => ("ArrowUp", 38, None),
            "ArrowDown" => ("ArrowDown", 40, None),
            "ArrowLeft" => ("ArrowLeft", 37, None),
            "ArrowRight" => ("ArrowRight", 39, None),
            "Home" => ("Home", 36, None),
            "End" => ("End", 35, None),
            "PageUp" => ("PageUp", 33, None),
            "PageDown" => ("PageDown", 34, None),
            _ => return Err("unsupported key".into()),
        };
        let dom_key = if key == "Space" { " " } else { key };
        let mut down = json!({
            "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
            "key": dom_key,
            "code": code,
            "windowsVirtualKeyCode": virtual_key,
            "nativeVirtualKeyCode": virtual_key,
        });
        if let Some(text) = text {
            down["text"] = text.into();
            down["unmodifiedText"] = text.into();
        }
        self.command("Input.dispatchKeyEvent", down).await?;
        self.command(
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": dom_key,
                "code": code,
                "windowsVirtualKeyCode": virtual_key,
                "nativeVirtualKeyCode": virtual_key,
            }),
        )
        .await?;
        Ok(())
    }
}

fn ax_text(value: &Value) -> String {
    match &value["value"] {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn ax_nodes(tree: &Value) -> Vec<AxNode> {
    tree["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ax_node)
        .collect()
}

/// The top-left corner and the rest of a box-model quad.
fn quad_of(value: &Value) -> Result<Vec<f64>, String> {
    let quad: Vec<f64> = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .collect();
    if quad.len() != 8 {
        return Err("the element is not visible".into());
    }
    let left = [quad[0], quad[2], quad[4], quad[6]]
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    let top = [quad[1], quad[3], quad[5], quad[7]]
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    Ok([vec![left, top], quad].concat())
}

fn ax_node(raw: &Value) -> AxNode {
    let mut node = AxNode {
        id: raw["nodeId"].as_str().unwrap_or_default().to_string(),
        parent: raw["parentId"].as_str().map(str::to_string),
        ignored: raw["ignored"].as_bool().unwrap_or(false),
        role: ax_text(&raw["role"]),
        name: ax_text(&raw["name"]),
        value: ax_text(&raw["value"]),
        dom_node: raw["backendDOMNodeId"].as_i64(),
        ..AxNode::default()
    };
    for property in raw["properties"].as_array().into_iter().flatten() {
        let value = &property["value"]["value"];
        match property["name"].as_str().unwrap_or_default() {
            "focused" => node.focused = value.as_bool().unwrap_or(false),
            "disabled" => node.disabled = value.as_bool().unwrap_or(false),
            "required" => node.required = value.as_bool().unwrap_or(false),
            "expanded" => node.expanded = value.as_bool(),
            "checked" | "pressed" => {
                node.checked = Some(match value {
                    Value::String(text) => text.clone(),
                    Value::Bool(flag) => flag.to_string(),
                    other => other.to_string(),
                })
            }
            _ => {}
        }
    }
    node
}

#[async_trait::async_trait]
impl BrowserPage for ChromiumPage {
    async fn navigate(&self, url: &str) -> Result<(), String> {
        let result = self.command("Page.navigate", json!({"url": url})).await?;
        if let Some(error) = result["errorText"].as_str().filter(|text| !text.is_empty()) {
            // `net::ERR_…` codes only; never the URL.
            let code: String = error.chars().take(60).collect();
            return Err(format!("navigation failed ({code})"));
        }
        self.settle().await;
        Ok(())
    }

    async fn back(&self) -> Result<bool, String> {
        let history = self.command("Page.getNavigationHistory", json!({})).await?;
        let index = history["currentIndex"].as_u64().unwrap_or(0) as usize;
        if index == 0 {
            return Ok(false);
        }
        let Some(entry) = history["entries"][index - 1]["id"].as_i64() else {
            return Ok(false);
        };
        self.command("Page.navigateToHistoryEntry", json!({"entryId": entry}))
            .await?;
        self.settle().await;
        Ok(true)
    }

    async fn location(&self) -> Result<PageLocation, String> {
        let tree = self.command("Page.getFrameTree", json!({})).await?;
        let frame = &tree["frameTree"]["frame"];
        let title = match self.evaluate("document.title").await {
            Ok(Value::String(title)) => title,
            _ => String::new(),
        };
        Ok(PageLocation {
            url: frame["url"].as_str().unwrap_or_default().to_string(),
            title,
            document: frame["loaderId"].as_str().unwrap_or_default().to_string(),
        })
    }

    async fn accessibility_tree(&self) -> Result<Vec<AxNode>, String> {
        let tree = self
            .command("Accessibility.getFullAXTree", json!({}))
            .await?;
        let mut nodes: Vec<AxNode> = ax_nodes(&tree);
        let infos = self.frame_infos().await.unwrap_or_default();
        for info in &infos {
            let Some(index) = self.session_index(info.session.as_deref()) else {
                continue;
            };
            let Ok(tree) = self
                .command_on(
                    info.session.as_deref(),
                    "Accessibility.getFullAXTree",
                    json!({"frameId": info.frame.id}),
                )
                .await
            else {
                continue;
            };
            let owner = match self.frame_owner(info, &infos).await {
                Some(owner) => nodes
                    .iter()
                    .find(|node| node.dom_node == Some(owner))
                    .map(|node| node.id.clone()),
                None => None,
            };
            let seen: std::collections::HashSet<i64> =
                nodes.iter().filter_map(|node| node.dom_node).collect();
            nodes.extend(
                frames::frame_nodes(ax_nodes(&tree), &info.frame.id, index, owner.as_deref())
                    .into_iter()
                    .filter(|node| node.dom_node.is_none_or(|dom| !seen.contains(&dom))),
            );
        }
        Ok(nodes)
    }

    async fn frames(&self) -> Result<Vec<PageFrame>, String> {
        Ok(self
            .frame_infos()
            .await?
            .into_iter()
            .map(|info| info.frame)
            .collect())
    }

    async fn element_facts(&self, node: i64) -> Result<ElementFacts, String> {
        let value = self
            .call_on(node, FACTS_FUNCTION, Vec::new(), false)
            .await?;
        serde_json::from_value(value).map_err(|_| "element facts were malformed".to_string())
    }

    async fn element(&self, node: i64) -> Result<LiveElement, String> {
        let facts = self.element_facts(node).await?;
        let (session, backend) = self.node_session(node)?;
        let partial = self
            .command_on(
                session.as_deref(),
                "Accessibility.getPartialAXTree",
                json!({"backendNodeId": backend, "fetchRelatives": false}),
            )
            .await?;
        let described = partial["nodes"]
            .as_array()
            .and_then(|nodes| nodes.first())
            .map(ax_node)
            .ok_or_else(|| "the element no longer exists".to_string())?;
        Ok(LiveElement {
            role: described.role,
            name: described.name,
            facts,
        })
    }

    async fn click(&self, node: i64) -> Result<(), String> {
        self.call_on(node, CLICK_FUNCTION, Vec::new(), true).await?;
        self.settle().await;
        Ok(())
    }

    async fn type_text(&self, node: i64, text: &str, submit: bool) -> Result<(), String> {
        self.call_on(node, FOCUS_FUNCTION, vec![Value::Bool(true)], true)
            .await?;
        if text.is_empty() {
            self.call_on(node, CLEAR_FUNCTION, Vec::new(), true).await?;
        } else {
            // Replaces the selection made above, as trusted input.
            self.command("Input.insertText", json!({"text": text}))
                .await?;
        }
        if submit {
            let submitted = self
                .call_on(node, SUBMIT_FUNCTION, Vec::new(), true)
                .await?;
            if submitted != Value::Bool(true) {
                self.key("Enter").await?;
            }
            self.settle().await;
        }
        Ok(())
    }

    async fn select(&self, node: i64, value: &str) -> Result<String, String> {
        let label = self
            .call_on(
                node,
                SELECT_FUNCTION,
                vec![Value::String(value.into())],
                true,
            )
            .await?;
        self.settle().await;
        Ok(label.as_str().unwrap_or_default().to_string())
    }

    async fn press(&self, node: Option<i64>, key: &str) -> Result<(), String> {
        if let Some(node) = node {
            self.call_on(node, FOCUS_FUNCTION, vec![Value::Bool(false)], true)
                .await?;
        }
        self.key(key).await?;
        self.settle().await;
        Ok(())
    }

    async fn text(
        &self,
        node: Option<i64>,
        frame: Option<&str>,
        max_chars: usize,
    ) -> Result<String, String> {
        let body = format!("(document.body ? document.body.innerText : '').slice(0, {max_chars})");
        let value = match (node, frame) {
            (Some(node), _) => {
                self.call_on(node, TEXT_FUNCTION, vec![json!(max_chars)], false)
                    .await?
            }
            (None, Some(frame)) => {
                let (session, context) = self.frame_world(frame).await?;
                self.evaluate_in(
                    session.as_deref(),
                    json!({"expression": body, "contextId": context, "returnByValue": true}),
                    COMMAND_TIMEOUT,
                )
                .await?
            }
            (None, None) => self.evaluate(&body).await?,
        };
        Ok(value.as_str().unwrap_or_default().to_string())
    }

    async fn screenshot(&self, node: Option<i64>) -> Result<Vec<u8>, String> {
        let mut params = json!({"format": "png"});
        if let Some(node) = node {
            self.call_on(node, SCROLL_FUNCTION, Vec::new(), false)
                .await?;
            let (session, backend) = self.node_session(node)?;
            let model = self
                .command_on(
                    session.as_deref(),
                    "DOM.getBoxModel",
                    json!({"backendNodeId": backend}),
                )
                .await
                .map_err(|_| "the element is not visible".to_string())?;
            let quad = quad_of(&model["model"]["border"])?;
            // An out-of-process frame reports its own viewport's coordinates.
            let (dx, dy) = self.frame_offset(session).await?;
            let xs = [quad[2], quad[4], quad[6], quad[8]].map(|x| x + dx);
            let ys = [quad[3], quad[5], quad[7], quad[9]].map(|y| y + dy);
            let left = xs.iter().copied().fold(f64::INFINITY, f64::min).max(0.0);
            let top = ys.iter().copied().fold(f64::INFINITY, f64::min).max(0.0);
            let right = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let bottom = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if right - left < 1.0 || bottom - top < 1.0 {
                return Err("the element is not visible".into());
            }
            params["clip"] = json!({
                "x": left, "y": top, "width": right - left, "height": bottom - top, "scale": 1
            });
        }
        let shot = self.command("Page.captureScreenshot", params).await?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(shot["data"].as_str().unwrap_or_default())
            .map_err(|_| "browser screenshot was malformed".to_string())?;
        if bytes.is_empty() || bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err("browser screenshot is empty or exceeds the output limit".into());
        }
        Ok(bytes)
    }

    async fn close(&self) {
        if let Some(mut browser) = self.browser.lock().await.take() {
            if self.owned {
                shutdown(&mut browser).await;
            } else {
                let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, self.page.clone().close()).await;
            }
        }
        self.handler.abort();
    }

    fn dialog(&self) -> Option<PageDialog> {
        dialog_slot(&self.dialog).clone()
    }

    async fn handle_dialog(&self, accept: bool, prompt_text: Option<&str>) -> Result<(), String> {
        let mut params = json!({"accept": accept});
        if let Some(text) = prompt_text {
            params["promptText"] = text.into();
        }
        self.command("Page.handleJavaScriptDialog", params).await?;
        *dialog_slot(&self.dialog) = None;
        self.settle().await;
        Ok(())
    }

    async fn cdp(
        &self,
        frame: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if !valid_method(method) {
            return Err("'method' must be a DevTools method such as DOM.getDocument".into());
        }
        let params = if params.is_null() { json!({}) } else { params };
        // A same-process frame shares the page's session; an
        // out-of-process one has its own.
        let session = match frame {
            None => None,
            Some(frame) => {
                self.frame_infos()
                    .await?
                    .into_iter()
                    .find(|info| info.frame.id == frame)
                    .ok_or("the frame is no longer part of the page")?
                    .session
            }
        };
        self.command_within(
            session.as_deref(),
            Cow::Owned(method.to_string()),
            params,
            timeout,
        )
        .await
    }

    async fn run_script(
        &self,
        frame: Option<&str>,
        script: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        let mut params = json!({
            "expression": format!("(async () => {{\n{script}\n}})()"),
            "awaitPromise": true,
            "returnByValue": true,
            "userGesture": true,
            "timeout": timeout.as_millis() as u64,
        });
        let session = match frame {
            None => None,
            Some(frame) => {
                let (session, context) = self.frame_world(frame).await?;
                params["contextId"] = context.into();
                session
            }
        };
        self.evaluate_in(session.as_deref(), params, timeout).await
    }

    async fn fill_login(
        &self,
        username: &str,
        secret: &str,
        submit: bool,
    ) -> Result<LoginFill, String> {
        let focus = |field: &str| {
            let expression = format!("({LOGIN_FOCUS_FUNCTION})({})", json!(field));
            async move { self.evaluate(&expression).await }
        };
        let mut filled = LoginFill::default();
        if !username.is_empty() && focus("user").await? == Value::Bool(true) {
            self.command("Input.insertText", json!({"text": username}))
                .await?;
            filled.username = true;
        }
        if focus("password").await? == Value::Bool(true) {
            // The secret travels only as input; a failure reports the
            // method, never the parameters.
            self.command("Input.insertText", json!({"text": secret}))
                .await?;
            filled.password = true;
        }
        if submit && filled.password {
            filled.submitted = self
                .evaluate(&format!("({LOGIN_SUBMIT_FUNCTION})()"))
                .await?
                == Value::Bool(true);
            self.settle().await;
        }
        Ok(filled)
    }
}
