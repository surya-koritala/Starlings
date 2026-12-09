//! Console: the `desktop_ui` tools, which act on the desktop app or web
//! dashboard window that shows the agent's conversation.
//!
//! The Linux analogue is the console a user is sitting at: the kernel never
//! draws it, a user-space client does. A client registers a [`ClientUi`]
//! with [`AgentKernelImpl::attach_client_ui`](crate::AgentKernelImpl::attach_client_ui);
//! the tools are offered only to an agent whose conversation such a window
//! is showing ([`ClientUi::attached`]), and every call goes through the
//! syscall gate like any other driver tool. The kernel checks each call's
//! arguments, reads a previewed file through the gate as the calling agent,
//! and hands the window one request; what the window answers is the result.

use super::Family;
use super::{optional_str, required_str, DriverClass, DriverContext, DriverSettings, DriverTool};
use crate::web::UNTRUSTED_WEB_CONTENT;
use crate::AgentId;
use futures_core::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// Family and toolset name.
pub const FAMILY_NAME: &str = "desktop_ui";
/// Largest file `desktop_preview` opens (8 MiB).
pub const MAX_PREVIEW_BYTES: usize = 8 * 1024 * 1024;

/// Panes `focus_pane` can bring forward.
pub const PANES: [&str; 7] = [
    "chat",
    "conversations",
    "memory",
    "skills",
    "mcp",
    "terminal",
    "preview",
];
/// Actions of `drive_preview`.
pub const DRIVE_ACTIONS: [&str; 9] = [
    "elements", "click", "hover", "type", "scroll", "press", "back", "forward", "reload",
];
/// Actions of `annotate_preview`.
pub const ANNOTATE_ACTIONS: [&str; 3] = ["add", "remove", "clear"];
/// Actions of `gui_tour`.
pub const TOUR_ACTIONS: [&str; 6] = ["targets", "show", "start", "next", "prev", "stop"];
/// Sides a tip or tour popover sits on.
pub const SIDES: [&str; 4] = ["top", "bottom", "left", "right"];
/// Colour modes of `set_theme`.
pub const MODES: [&str; 3] = ["light", "dark", "system"];
/// Accent colours of `set_theme`.
pub const ACCENTS: [&str; 7] = [
    "default", "blue", "violet", "green", "amber", "rose", "slate",
];
/// Densities of `set_theme`.
pub const DENSITIES: [&str; 2] = ["comfortable", "compact"];

/// `[desktop_ui]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiSettings {
    /// Offer the `desktop_ui` tools in turns a desktop or web window shows.
    pub enabled: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl UiSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// A window of a desktop or web client that shows conversations. The
/// client implements it and registers it with
/// [`AgentKernelImpl::attach_client_ui`](crate::AgentKernelImpl::attach_client_ui).
#[async_trait::async_trait]
pub trait ClientUi: Send + Sync {
    /// Whether a window is showing `agent`'s conversation now.
    fn attached(&self, agent: AgentId) -> bool;
    /// Carry one checked `tool` call to that window and return its answer.
    async fn request(&self, agent: AgentId, tool: &str, arguments: Value) -> Result<Value, String>;
}

/// Whether `tool` is one of the `desktop_ui` tools.
pub fn is_ui_tool(tool: &str) -> bool {
    tools().iter().any(|candidate| candidate.name == tool)
}

/// The family's entry in [`super::FAMILIES`].
pub const FAMILY: Family = Family {
    name: FAMILY_NAME,
    tools,
    available,
    call,
};

fn enumeration(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn tools() -> Vec<DriverTool> {
    use DriverClass::{Read, Write};
    let target =
        json!({"type": "string", "description": "CSS selector of the element. Prefer a ref."});
    let element =
        json!({"type": "string", "description": "Element ref from drive_preview action=elements"});
    vec![
        DriverTool::new(
            "read_terminal",
            Read,
            "Read a terminal pane of the app window showing this chat. With no terminal, the most recent one; with no lines asked, the last screenful. Returns {terminal, title, total_lines, start, end, text, terminals}; terminals lists every open terminal pane.",
            object(
                json!({
                    "terminal": {"type": "string", "description": "Terminal id from an earlier read"},
                    "start_line": {"type": "integer", "minimum": 0, "description": "First line, 0 = oldest"},
                    "count": {"type": "integer", "minimum": 1, "description": "Lines to read"}
                }),
                &[],
            ),
        ),
        DriverTool::new(
            "close_terminal",
            Write,
            "Close a terminal pane of the app window. A command still running in it is stopped.",
            object(json!({"terminal": {"type": "string", "description": "Terminal id from read_terminal"}}), &["terminal"]),
        ),
        DriverTool::new(
            "desktop_preview",
            Write,
            "The app's preview pane beside this chat. open shows a page served on this computer (http://localhost:PORT/...) or an .html, .htm or .svg file of your workspace; close closes it; read returns the text the page shows (start and count page through it).",
            object(
                json!({
                    "action": enumeration(&["open", "close", "read"]),
                    "target": {"type": "string", "description": "open: a localhost address or a file path"},
                    "label": {"type": "string", "description": "open: title of the pane"},
                    "start": {"type": "integer", "minimum": 0, "description": "read: first character"},
                    "count": {"type": "integer", "minimum": 1, "description": "read: characters to return"}
                }),
                &["action"],
            ),
        ),
        DriverTool::new(
            "drive_preview",
            Write,
            "Use the page in the preview pane. Start with action=elements: it lists the page's links, buttons and fields as refs; act by ref (click, hover, type with submit, press a key, scroll by amount or to top/bottom, back, forward, reload). Each action answers with what changed.",
            object(
                json!({
                    "action": enumeration(&DRIVE_ACTIONS),
                    "ref": element,
                    "selector": target,
                    "text": {"type": "string", "description": "type: the text to enter"},
                    "submit": {"type": "boolean", "description": "type: submit the form after"},
                    "key": {"type": "string", "description": "press: key name such as Enter or Escape"},
                    "amount": {"type": "integer", "description": "scroll: pixels, negative is up"},
                    "to": enumeration(&["top", "bottom"]),
                    "max": {"type": "integer", "minimum": 1, "description": "elements: most refs to list"}
                }),
                &["action"],
            ),
        ),
        DriverTool::new(
            "annotate_preview",
            Write,
            "Mark an element of the page in the preview pane for the user: add draws a labelled outline that stays until removed, remove takes one mark away by its id, clear removes every mark.",
            object(
                json!({
                    "action": enumeration(&ANNOTATE_ACTIONS),
                    "ref": element,
                    "selector": target,
                    "label": {"type": "string", "description": "add: short caption"},
                    "id": {"type": "string", "description": "remove: the mark's id"}
                }),
                &["action"],
            ),
        ),
        DriverTool::new(
            "read_window_below",
            Read,
            "Name the application window right behind the Starlings desktop window, which is usually what the user is working in. Returns {window: {app, title, bounds}, platform}; title may be empty when the system withholds it. Never captures the screen. Desktop app only.",
            object(json!({}), &[]),
        ),
        DriverTool::new(
            "focus_pane",
            Write,
            "Bring a pane of the app window forward: chat (the message box), conversations, memory, skills, mcp, terminal or preview.",
            object(json!({"pane": enumeration(&PANES)}), &["pane"]),
        ),
        DriverTool::new(
            "react_to_message",
            Write,
            "Put an emoji reaction on a message of this chat, as a person would. messages_back counts back from the user's latest message (0); remove takes the reaction away.",
            object(
                json!({
                    "emoji": {"type": "string", "description": "One emoji"},
                    "messages_back": {"type": "integer", "minimum": 0},
                    "remove": {"type": "boolean"}
                }),
                &["emoji"],
            ),
        ),
        DriverTool::new(
            "gui_tour",
            Write,
            "Walk the user through the app window. targets lists the parts that can be pointed at (selectors); show points at one with a title and text; start runs steps (or the built-in tour); next, prev and stop move through it.",
            object(
                json!({
                    "action": enumeration(&TOUR_ACTIONS),
                    "selector": {"type": "string", "description": "show: a selector from targets"},
                    "title": {"type": "string"},
                    "text": {"type": "string"},
                    "side": enumeration(&SIDES),
                    "steps": {
                        "type": "array",
                        "items": object(
                            json!({
                                "selector": {"type": "string"},
                                "title": {"type": "string"},
                                "text": {"type": "string"},
                                "side": enumeration(&SIDES)
                            }),
                            &["text"],
                        )
                    }
                }),
                &["action"],
            ),
        ),
        DriverTool::new(
            "show_tip",
            Write,
            "Show a one-sentence tip bubble in the app window, pointing at a part of it (a selector from gui_tour targets) or centred.",
            object(
                json!({
                    "text": {"type": "string"},
                    "selector": {"type": "string"},
                    "title": {"type": "string"},
                    "side": enumeration(&SIDES)
                }),
                &["text"],
            ),
        ),
        DriverTool::new(
            "set_theme",
            Write,
            "Change how the app window looks: colour mode (light, dark, system), accent colour and density. Give at least one.",
            object(
                json!({
                    "mode": enumeration(&MODES),
                    "accent": enumeration(&ACCENTS),
                    "density": enumeration(&DENSITIES)
                }),
                &[],
            ),
        ),
        DriverTool::new(
            "desktop_project",
            Write,
            "The app's projects. list returns the project folder of new conversations and the recent conversations; open makes a folder the project of new conversations and opens a new conversation there when this turn ends; switch opens another conversation (id or title) when this turn ends.",
            object(
                json!({
                    "action": enumeration(&["list", "open", "switch"]),
                    "path": {"type": "string", "description": "open: a folder, relative to your workspace or absolute"},
                    "conversation": {"type": "string", "description": "switch: conversation id or title"}
                }),
                &["action"],
            ),
        )
        // A person confirms the exact call in guarded mode (and for gateway
        // and webhook turns, which run guarded); open mode approves it and
        // records that in the receipt.
        .with_approval(crate::tools::ApprovalPolicy::User),
    ]
}

fn available(_tool: &str, settings: &DriverSettings) -> bool {
    settings.ui.enabled
}

fn one_of(arguments: &Value, name: &str, allowed: &[&str]) -> Result<Option<String>, String> {
    match optional_str(arguments, name) {
        None => Ok(None),
        Some(value) if allowed.contains(&value) => Ok(Some(value.to_string())),
        Some(_) => Err(format!("`{name}` must be one of: {}", allowed.join(", "))),
    }
}

fn required_one_of(arguments: &Value, name: &str, allowed: &[&str]) -> Result<String, String> {
    one_of(arguments, name, allowed)?.ok_or_else(|| format!("`{name}` is required"))
}

/// A whole number argument no smaller than `floor`.
fn number(arguments: &Value, name: &str, floor: i64) -> Result<Option<i64>, String> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .filter(|number| *number >= floor)
            .map(Some)
            .ok_or_else(|| format!("`{name}` must be a whole number of at least {floor}")),
    }
}

/// Copy the named arguments that are set.
fn pick(arguments: &Value, names: &[&str]) -> Map<String, Value> {
    names
        .iter()
        .filter_map(|name| {
            arguments
                .get(*name)
                .filter(|value| !value.is_null())
                .map(|value| (name.to_string(), value.clone()))
        })
        .collect()
}

/// A page served on this computer.
fn local_address(target: &str) -> Option<String> {
    let url = reqwest::Url::parse(target).ok()?;
    let local = matches!(url.host_str()?, "localhost" | "127.0.0.1" | "[::1]");
    (matches!(url.scheme(), "http" | "https") && local).then(|| url.to_string())
}

fn previewable(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".html", ".htm", ".svg"]
        .iter()
        .any(|end| lower.ends_with(end))
}

fn one_emoji(text: &str) -> bool {
    let count = text.chars().count();
    (1..=8).contains(&count)
        && !text
            .chars()
            .any(|c| c.is_ascii_alphanumeric() || c.is_whitespace() || c.is_control())
}

/// Check one call and build the request the window receives.
async fn request(tool: &str, arguments: &Value, context: &DriverContext) -> Result<Value, String> {
    let checked = match tool {
        "read_terminal" => {
            number(arguments, "start_line", 0)?;
            number(arguments, "count", 1)?;
            pick(arguments, &["terminal", "start_line", "count"])
        }
        "close_terminal" => {
            required_str(arguments, "terminal")?;
            pick(arguments, &["terminal"])
        }
        "desktop_preview" => {
            let action = required_one_of(arguments, "action", &["open", "close", "read"])?;
            number(arguments, "start", 0)?;
            number(arguments, "count", 1)?;
            let mut checked = pick(arguments, &["action", "label", "start", "count"]);
            if action == "open" {
                let target = required_str(arguments, "target")?.trim();
                if target.contains("://") {
                    let url = local_address(target).ok_or(
                        "the preview shows pages served on this computer (http://localhost:PORT/...); use the browser tools for other sites",
                    )?;
                    checked.insert("kind".into(), json!("url"));
                    checked.insert("target".into(), json!(url));
                } else if previewable(target) {
                    // Read as the calling agent, through the gate.
                    let bytes = context.read_file(target, MAX_PREVIEW_BYTES).await?;
                    let content = String::from_utf8(bytes)
                        .map_err(|_| format!("{target} is not UTF-8 text"))?;
                    checked.insert("kind".into(), json!("html"));
                    checked.insert("target".into(), json!(target));
                    checked.insert("content".into(), json!(content));
                } else {
                    return Err(
                        "the preview opens a localhost address or an .html, .htm or .svg file"
                            .into(),
                    );
                }
            }
            checked
        }
        "drive_preview" => {
            let action = required_one_of(arguments, "action", &DRIVE_ACTIONS)?;
            one_of(arguments, "to", &["top", "bottom"])?;
            number(arguments, "max", 1)?;
            if let Some(amount) = arguments.get("amount").filter(|value| !value.is_null()) {
                amount.as_i64().ok_or("`amount` must be a whole number")?;
            }
            let has_target = optional_str(arguments, "ref").is_some()
                || optional_str(arguments, "selector").is_some();
            if matches!(action.as_str(), "click" | "hover" | "type") && !has_target {
                return Err(format!(
                    "{action} needs a ref from action=elements or a selector"
                ));
            }
            if action == "type" && arguments.get("text").and_then(Value::as_str).is_none() {
                return Err("type needs the text to enter".into());
            }
            if action == "press" {
                required_str(arguments, "key")?;
            }
            pick(
                arguments,
                &[
                    "action", "ref", "selector", "text", "submit", "key", "amount", "to", "max",
                ],
            )
        }
        "annotate_preview" => {
            let action = required_one_of(arguments, "action", &ANNOTATE_ACTIONS)?;
            if action == "add"
                && optional_str(arguments, "ref").is_none()
                && optional_str(arguments, "selector").is_none()
            {
                return Err(
                    "add needs a ref from drive_preview action=elements or a selector".into(),
                );
            }
            if action == "remove" {
                required_str(arguments, "id")?;
            }
            pick(arguments, &["action", "ref", "selector", "label", "id"])
        }
        "read_window_below" => Map::new(),
        "focus_pane" => {
            required_one_of(arguments, "pane", &PANES)?;
            pick(arguments, &["pane"])
        }
        "react_to_message" => {
            let emoji = required_str(arguments, "emoji")?.trim();
            if !one_emoji(emoji) {
                return Err("`emoji` must be one emoji".into());
            }
            number(arguments, "messages_back", 0)?;
            let mut checked = pick(arguments, &["messages_back", "remove"]);
            checked.insert("emoji".into(), json!(emoji));
            checked
        }
        "gui_tour" => {
            let action = required_one_of(arguments, "action", &TOUR_ACTIONS)?;
            one_of(arguments, "side", &SIDES)?;
            if action == "show" {
                required_str(arguments, "text")?;
            }
            if let Some(steps) = arguments.get("steps").filter(|value| !value.is_null()) {
                let steps = steps.as_array().ok_or("`steps` must be a list")?;
                for step in steps {
                    required_str(step, "text").map_err(|_| "every step needs its `text`")?;
                    one_of(step, "side", &SIDES)?;
                }
            }
            pick(
                arguments,
                &["action", "selector", "title", "text", "side", "steps"],
            )
        }
        "show_tip" => {
            required_str(arguments, "text")?;
            one_of(arguments, "side", &SIDES)?;
            pick(arguments, &["text", "selector", "title", "side"])
        }
        "set_theme" => {
            let mode = one_of(arguments, "mode", &MODES)?;
            let accent = one_of(arguments, "accent", &ACCENTS)?;
            let density = one_of(arguments, "density", &DENSITIES)?;
            if mode.is_none() && accent.is_none() && density.is_none() {
                return Err("give a mode, an accent or a density".into());
            }
            pick(arguments, &["mode", "accent", "density"])
        }
        "desktop_project" => {
            let action = required_one_of(arguments, "action", &["list", "open", "switch"])?;
            let mut checked = pick(arguments, &["action", "conversation"]);
            match action.as_str() {
                "open" => {
                    let folder = project_folder(required_str(arguments, "path")?, context).await?;
                    checked.insert("path".into(), json!(folder.display().to_string()));
                }
                "switch" => {
                    required_str(arguments, "conversation")?;
                }
                _ => {}
            }
            checked
        }
        _ => return Err(format!("no driver serves '{tool}'")),
    };
    Ok(Value::Object(checked))
}

/// The folder `desktop_project` open makes the project of new
/// conversations, given relative to the agent's workspace or absolute. The
/// call was approved for this exact path (by a person, or by open mode). In
/// open mode any folder will do; in guarded mode a folder of the workspace
/// must also pass the gate's own path check, and the file-system root and
/// the home folder are refused.
async fn project_folder(path: &str, context: &DriverContext) -> Result<std::path::PathBuf, String> {
    let kernel = context.kernel()?;
    let workspace = kernel
        .sandbox_manager
        .workspace_dir_for_agent(context.agent()?)
        .and_then(|root| std::fs::canonicalize(root).ok())
        .ok_or("this conversation has no workspace to choose a project folder in")?;
    let folder =
        std::fs::canonicalize(workspace.join(path)).map_err(|error| format!("{path}: {error}"))?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    if kernel.security_mode() == crate::config::SecurityMode::Open {
        return Ok(folder);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .and_then(|home| std::fs::canonicalize(home).ok());
    if folder.parent().is_none() || Some(&folder) == home.as_ref() {
        return Err(format!("{} cannot be a project folder", folder.display()));
    }
    if folder.starts_with(&workspace) {
        context
            .call_tool("list_directory", json!({"path": path}))
            .await?;
    }
    Ok(folder)
}

/// Tools whose answer carries text the agent did not write (a page, a
/// terminal, another program's window title).
fn untrusted(tool: &str, arguments: &Value) -> bool {
    match tool {
        "read_terminal" | "drive_preview" | "read_window_below" => true,
        "desktop_preview" => arguments.get("action").and_then(Value::as_str) == Some("read"),
        _ => false,
    }
}

/// Serve one call: check it, then hand it to the window showing the agent.
pub async fn serve(tool: &str, arguments: Value, context: &DriverContext) -> Result<Value, String> {
    if !context.settings.ui.enabled {
        return Err(format!(
            "{tool} is turned off (`[desktop_ui] enabled = false`)"
        ));
    }
    let agent = context.agent()?;
    let window = context
        .client_ui()
        .ok_or("no desktop app or web dashboard window is showing this conversation")?;
    let checked = request(tool, &arguments, context).await?;
    let mut answer = window.request(agent, tool, checked.clone()).await?;
    if untrusted(tool, &checked) {
        if let Value::Object(fields) = &mut answer {
            fields.insert("trust".into(), json!(UNTRUSTED_WEB_CONTENT));
        }
    }
    Ok(answer)
}

fn call<'a>(
    tool: &'a str,
    arguments: Value,
    context: &'a DriverContext,
) -> BoxFuture<'a, Result<Value, String>> {
    Box::pin(serve(tool, arguments, context))
}

impl crate::AgentKernelImpl {
    /// Register a client window ([`ClientUi`]). From then on the
    /// `desktop_ui` tools are offered to every agent whose conversation one
    /// of its windows shows, unless `[desktop_ui] enabled = false`.
    pub fn attach_client_ui(&self, ui: Arc<dyn ClientUi>) {
        self.resource_broker.drivers().add_client_ui(ui);
        self.tool_registry.set_offer_client_ui_tools(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Window {
        showing: Option<AgentId>,
        seen: Mutex<Vec<(String, Value)>>,
    }

    #[async_trait::async_trait]
    impl ClientUi for Window {
        fn attached(&self, agent: AgentId) -> bool {
            self.showing == Some(agent)
        }

        async fn request(
            &self,
            _agent: AgentId,
            tool: &str,
            arguments: Value,
        ) -> Result<Value, String> {
            self.seen
                .lock()
                .unwrap()
                .push((tool.to_string(), arguments.clone()));
            Ok(json!({"ok": true, "tool": tool}))
        }
    }

    fn context(window: &Arc<Window>, agent: AgentId, enabled: bool) -> DriverContext {
        let settings = DriverSettings {
            ui: UiSettings { enabled },
            ..DriverSettings::default()
        };
        DriverContext::operator(Arc::new(settings))
            .with_agent(agent)
            .with_client_ui(vec![window.clone() as Arc<dyn ClientUi>])
    }

    #[tokio::test]
    async fn calls_reach_the_window_showing_the_agent_checked() {
        let agent = AgentId::new_v4();
        let window = Arc::new(Window {
            showing: Some(agent),
            ..Window::default()
        });
        let context = context(&window, agent, true);
        let answer = serve(
            "focus_pane",
            json!({"pane": "terminal", "extra": 1}),
            &context,
        )
        .await
        .unwrap();
        assert_eq!(answer["ok"], true);
        let read = serve("read_terminal", json!({"count": 5}), &context)
            .await
            .unwrap();
        assert_eq!(read["trust"], UNTRUSTED_WEB_CONTENT);
        serve(
            "set_theme",
            json!({"mode": "light", "accent": "green"}),
            &context,
        )
        .await
        .unwrap();
        let seen = window.seen.lock().unwrap().clone();
        assert_eq!(seen[0], ("focus_pane".into(), json!({"pane": "terminal"})));
        assert_eq!(seen[1].1, json!({"count": 5}));
        assert_eq!(seen[2].1, json!({"mode": "light", "accent": "green"}));
    }

    #[tokio::test]
    async fn bad_arguments_never_reach_the_window() {
        let agent = AgentId::new_v4();
        let window = Arc::new(Window {
            showing: Some(agent),
            ..Window::default()
        });
        let context = context(&window, agent, true);
        for (tool, arguments, expected) in [
            ("focus_pane", json!({"pane": "kernel"}), "must be one of"),
            ("set_theme", json!({}), "give a mode"),
            ("drive_preview", json!({"action": "click"}), "needs a ref"),
            (
                "drive_preview",
                json!({"action": "type", "ref": "a"}),
                "text to enter",
            ),
            ("annotate_preview", json!({"action": "add"}), "needs a ref"),
            (
                "react_to_message",
                json!({"emoji": "thumbs up"}),
                "one emoji",
            ),
            ("read_terminal", json!({"start_line": -1}), "at least 0"),
            (
                "desktop_preview",
                json!({"action": "open", "target": "https://example.com/"}),
                "served on this computer",
            ),
            (
                "desktop_preview",
                json!({"action": "open", "target": "notes.txt"}),
                ".html",
            ),
            (
                "gui_tour",
                json!({"action": "start", "steps": [{"title": "x"}]}),
                "needs its `text`",
            ),
            (
                "desktop_project",
                json!({"action": "open"}),
                "`path` is required",
            ),
        ] {
            let error = serve(tool, arguments, &context).await.unwrap_err();
            assert!(error.contains(expected), "{tool}: {error}");
        }
        assert!(window.seen.lock().unwrap().is_empty());
        let local = serve(
            "desktop_preview",
            json!({"action": "open", "target": "http://localhost:5173/app"}),
            &context,
        )
        .await;
        assert!(local.is_ok());
        assert_eq!(
            window.seen.lock().unwrap()[0].1,
            json!({"action": "open", "kind": "url", "target": "http://localhost:5173/app"})
        );
        assert!(serve("react_to_message", json!({"emoji": "👍"}), &context)
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn no_window_or_turned_off_fails_with_the_reason() {
        let agent = AgentId::new_v4();
        let elsewhere = Arc::new(Window {
            showing: Some(AgentId::new_v4()),
            ..Window::default()
        });
        let error = serve(
            "show_tip",
            json!({"text": "hi"}),
            &context(&elsewhere, agent, true),
        )
        .await
        .unwrap_err();
        assert!(error.contains("no desktop app"), "{error}");
        let showing = Arc::new(Window {
            showing: Some(agent),
            ..Window::default()
        });
        let error = serve(
            "show_tip",
            json!({"text": "hi"}),
            &context(&showing, agent, false),
        )
        .await
        .unwrap_err();
        assert!(error.contains("[desktop_ui] enabled = false"), "{error}");
        assert!(showing.seen.lock().unwrap().is_empty());
    }

    #[test]
    fn every_tool_is_a_write_or_a_read_and_only_project_changes_ask() {
        for tool in tools() {
            assert!(is_ui_tool(tool.name));
            let approval = if tool.name == "desktop_project" {
                crate::tools::ApprovalPolicy::User
            } else {
                crate::tools::ApprovalPolicy::None
            };
            assert_eq!(tool.approval, approval, "{}", tool.name);
            let read = matches!(tool.name, "read_terminal" | "read_window_below");
            assert_eq!(tool.class == DriverClass::Read, read, "{}", tool.name);
        }
    }
}
