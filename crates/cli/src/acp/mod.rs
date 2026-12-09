//! `starlings acp`: an Agent Client Protocol agent on standard input and
//! output, so an editor that speaks ACP can drive Starlings.
//!
//! The agent is a thin translation layer. A session is a conversation
//! thread on the in-process [`ConversationHub`](harness_server::ConversationHub); `session/prompt` is a turn;
//! the turn's items become `session/update` notifications; a tool call that
//! needs approval becomes a `session/request_permission` request and the
//! client's answer becomes the turn's `tool_approval` answer. Nothing here
//! runs a tool or decides what may run: every call still goes through the
//! kernel's syscall gate, and a permission the client grants is the same
//! exact, single-use approval any other surface gives.
//!
//! All ACP wire types live in [`schema`](crate::acp::schema), which names the specification
//! version it targets. The agent is exercised by the in-process client in
//! `crates/cli/tests/acp.rs` and by acpx, a published ACP client
//! (`scripts/acp_client_check.py`).

/// `starlings acp --setup-browser`.
pub mod browser;
pub mod schema;
/// `starlings acp --check` and `--setup`.
pub mod setup;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use harness::render::render_report;
use harness::state::Report;
use harness_server::{ConversationHub, LocalEvent};
use kernel::config::{AcpSettings, Config};
use kernel::connector::AgentConnector;
use kernel::conversation::{
    ClientCapabilities, ServerRequest, ServerRequestAnswer, ServerRequestBody, StopReason,
    TurnImage, TurnItem, TurnMode,
};
use kernel::{AgentConfig, AgentId, AgentKernelImpl, Priority};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

use crate::commands::{configured_model, Chat, Effect};
use schema::{
    error_code, method, AgentCapabilities, AgentInfo, AuthMethod, AuthenticateParams, CancelParams,
    ConfigOption, ConfigOptionValue, ContentBlock, ElicitationParams, ElicitationResult, Incoming,
    InitializeParams, InitializeResult, ListSessionsParams, ListSessionsResult, LoadSessionParams,
    ModelChoice, NewSessionParams, NewSessionResult, Outgoing, PermissionOption,
    PermissionOptionKind, PermissionOutcome, PermissionToolCall, PlanEntry, PromptCapabilities,
    PromptParams, PromptResult, RequestPermissionParams, RequestPermissionResult, RpcError,
    SessionCapabilities, SessionInfo, SessionMode, SessionModeState, SessionModelState,
    SessionNotification, SessionRefParams, SessionState, SessionUpdate, SetConfigOptionParams,
    SetModeParams, SetModelParams, ToolCallContent, ToolCallStatus, ToolKind, OPTION_ALLOW,
    OPTION_ALLOW_SESSION, OPTION_CHOICE, OPTION_REJECT, OPTION_SKIP, PROTOCOL_VERSION,
};

/// Longest line accepted from the client.
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Settings of the ACP agent.
#[derive(Debug, Clone)]
pub struct AcpConfig {
    /// Provider of the agents created by `session/new`.
    pub provider: String,
    /// Permission profile of those agents.
    pub profile: String,
    /// Run prompts through the orchestrator (`auto` mode: triage decides
    /// whether to plan) instead of straight to the agent loop.
    pub orchestrate: bool,
    /// The configuration the agent started with: `[acp]`, and what the
    /// chat commands and the model switch read.
    pub config: Config,
}

struct Session {
    thread: AgentId,
    /// The running prompt's turn id.
    turn: Option<String>,
    /// How prompts are driven (`session/set_mode`).
    base: TurnMode,
    /// `/dry-run` or mode `dry-run`: run the following prompts in dry-run
    /// mode.
    dry_run: bool,
    /// The chat commands' view of the session.
    chat: Arc<AsyncMutex<Chat>>,
}

const MODE_DIRECT: &str = "direct";
const MODE_AUTO: &str = "auto";
const MODE_ORCHESTRATE: &str = "orchestrate";
const MODE_DRY_RUN: &str = "dry-run";
/// Authentication method: the provider that is already configured.
pub const AUTH_CONFIGURED: &str = "configured-provider";
/// Authentication method: `starlings setup` in a terminal.
pub const AUTH_SETUP: &str = "starlings-setup";

/// The session modes, as offered to the client.
pub const MODES: &[SessionMode] = &[
    SessionMode {
        id: MODE_DIRECT,
        name: "Direct",
        description: "Prompts go straight to the agent.",
    },
    SessionMode {
        id: MODE_AUTO,
        name: "Auto",
        description: "Triage decides between a direct answer and a plan.",
    },
    SessionMode {
        id: MODE_ORCHESTRATE,
        name: "Plan first",
        description: "Research, report a plan and wait for approval before any change.",
    },
    SessionMode {
        id: MODE_DRY_RUN,
        name: "Dry run",
        description: "Changing tool calls are judged, not executed.",
    },
];

/// The turn mode and dry-run flag of mode `id`. `current` is kept as the
/// turn mode under dry run.
fn mode_of(id: &str, current: TurnMode) -> Option<(TurnMode, bool)> {
    Some(match id {
        MODE_DIRECT => (TurnMode::Direct, false),
        MODE_AUTO => (TurnMode::Auto, false),
        MODE_ORCHESTRATE => (TurnMode::Orchestrate, false),
        MODE_DRY_RUN => (current, true),
        _ => return None,
    })
}

impl Session {
    fn mode_id(&self) -> &'static str {
        match (self.dry_run, self.base) {
            (true, _) => MODE_DRY_RUN,
            (false, TurnMode::Direct) => MODE_DIRECT,
            (false, TurnMode::Auto) => MODE_AUTO,
            (false, TurnMode::Orchestrate) => MODE_ORCHESTRATE,
        }
    }
}

/// Chat commands that leave the conversation or need a terminal: a session
/// is opened, listed and closed by the editor.
const NOT_OVER_ACP: &[&str] = &[
    "quit",
    "exit",
    "q",
    "clear",
    "new",
    "resume",
    "sessions",
    "history",
    "switch",
    "peripheral",
];
/// Other names the chat knows its commands by.
const CHAT_ALIASES: &[&str] = &["compact", "usage", "?"];

/// The chat's commands that also run in a session: name, description, hint.
fn chat_commands() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    crate::commands::COMMANDS
        .iter()
        .filter_map(|(usage, description)| {
            let (name, hint) = usage.split_once(' ').unwrap_or((usage, ""));
            let name = name.strip_prefix('/')?;
            (!NOT_OVER_ACP.contains(&name) && !COMMANDS.iter().any(|(own, ..)| *own == name))
                .then_some((name, *description, hint))
        })
}

/// What a chat command asks of the prompt it came in.
enum Served {
    /// Answer with this text.
    Reply(String),
    /// Show the text, then run the input as the prompt's turn.
    Turn(String, String),
}

/// The slash commands a prompt may be, as offered in
/// `available_commands_update`. They are operator commands on the session's
/// thread, served by the conversation hub; none is a tool the model can call.
pub const COMMANDS: &[(&str, &str, Option<&str>)] = &[
    ("checkpoints", "List this session's file checkpoints", None),
    (
        "rewind",
        "Restore files and/or fork the conversation to before a checkpoint (default: the latest turn)",
        Some("[ID] [--files|--conversation|--both] [--force]"),
    ),
    ("undo", "Undo the last changing step (files)", Some("[--force]")),
    (
        "dry-run",
        "Judge changing tool calls instead of running them, for the following prompts",
        Some("[on|off]"),
    ),
    ("skills", "List the skills that apply to this session", None),
    (
        "receipt",
        "Show the verified receipt of the latest turn, with its sub-agents' and verifiers'",
        Some("[RECEIPT_ID]"),
    ),
    (
        "skill",
        "Enable or disable a skill",
        Some("enable|disable NAME [SCOPE]"),
    ),
];

fn available_commands(chat: bool) -> SessionUpdate {
    let command = |name: &str, description: &str, hint: Option<&str>| schema::AvailableCommand {
        name: name.into(),
        description: description.into(),
        input: hint.map(|hint| schema::AvailableCommandInput { hint: hint.into() }),
    };
    let mut available_commands: Vec<_> = COMMANDS
        .iter()
        .map(|(name, description, hint)| command(name, description, *hint))
        .collect();
    if chat {
        available_commands.extend(chat_commands().map(|(name, description, hint)| {
            command(name, description, (!hint.is_empty()).then_some(hint))
        }));
    }
    SessionUpdate::AvailableCommandsUpdate { available_commands }
}

/// The skills of a thread as text.
fn render_skills(skills: &[kernel::conversation::ThreadSkill]) -> String {
    if skills.is_empty() {
        return "No skills apply to this session.\n".into();
    }
    skills
        .iter()
        .map(|skill| {
            format!(
                "{} {} [{}] {}{} — {}\n",
                skill.name,
                skill.version,
                skill.scope,
                if skill.enabled { "enabled" } else { "disabled" },
                if skill.enabled && !skill.visible {
                    " (shadowed)"
                } else {
                    ""
                },
                skill.description
            )
        })
        .collect()
}

type Pending = oneshot::Sender<Result<Value, RpcError>>;

struct Shared {
    hub: ConversationHub,
    kernel: Arc<AgentKernelImpl>,
    config: AcpConfig,
    out: mpsc::UnboundedSender<Outgoing>,
    pending: Mutex<HashMap<u64, Pending>>,
    next_id: AtomicU64,
    sessions: Mutex<HashMap<String, Session>>,
    initialized: AtomicBool,
    /// The client shows `elicitation/create` forms.
    forms: AtomicBool,
    /// The provider new sessions run on; replaced when `authenticate`
    /// finds a configuration written since the agent started.
    provider: Mutex<String>,
    /// The configured provider's model ids, asked for once.
    models: tokio::sync::OnceCell<Vec<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn invalid_params(message: impl Into<String>) -> RpcError {
    RpcError::new(error_code::INVALID_PARAMS, message)
}

fn internal(message: impl std::fmt::Display) -> RpcError {
    RpcError::new(error_code::INTERNAL_ERROR, message.to_string())
}

fn params<T: serde::de::DeserializeOwned>(value: Option<Value>) -> Result<T, RpcError> {
    serde_json::from_value(value.unwrap_or(Value::Null))
        .map_err(|error| invalid_params(format!("invalid parameters: {error}")))
}

/// The ACP category of a Starlings tool.
pub fn tool_kind(name: &str) -> ToolKind {
    match name {
        "read_file" | "list_directory" | "todo_read" | "memory_query" | "check_inbox"
        | "git_status" | "git_diff" | "delegation_status" | "process_list" => ToolKind::Read,
        "write_file" | "edit_file" | "create_file" | "apply_patch" | "todo_write"
        | "memory_store" | "git_commit" => ToolKind::Edit,
        "delete_file" => ToolKind::Delete,
        "grep" | "glob" | "web_search" | "discover_agents" | "tool_search" => ToolKind::Search,
        "run_command" | "process_kill" | "process_input" => ToolKind::Execute,
        "web_fetch" | "browse_url" | "http_get" => ToolKind::Fetch,
        "ask_user" => ToolKind::Think,
        _ => ToolKind::Other,
    }
}

/// Take the images out of a prompt: image blocks and embedded resources
/// that carry an image.
pub fn prompt_images(blocks: Vec<ContentBlock>) -> (Vec<ContentBlock>, Vec<TurnImage>) {
    let mut images = Vec::new();
    let mut rest = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Image { mime_type, data } if !data.is_empty() => {
                images.push(TurnImage {
                    media_type: mime_type,
                    data,
                });
            }
            ContentBlock::Resource { resource }
                if resource.blob.is_some()
                    && resource
                        .mime_type
                        .as_deref()
                        .is_some_and(|kind| kernel::vision::IMAGE_MEDIA_TYPES.contains(&kind)) =>
            {
                images.push(TurnImage {
                    media_type: resource.mime_type.unwrap_or_default(),
                    data: resource.blob.unwrap_or_default(),
                });
            }
            other => rest.push(other),
        }
    }
    (rest, images)
}

/// The text of a prompt. Audio is not accepted (the agent does not declare
/// it), nor is an image left in `blocks` (see [`prompt_images`]); both are
/// named so the model knows they were dropped.
pub fn prompt_text(blocks: &[ContentBlock]) -> String {
    let mut text = String::new();
    for block in blocks {
        if !text.is_empty() {
            text.push('\n');
        }
        match block {
            ContentBlock::Text { text: part } => text.push_str(part),
            ContentBlock::ResourceLink { uri, name } if name.is_empty() => text.push_str(uri),
            ContentBlock::ResourceLink { uri, name } => text.push_str(&format!("[{name}]({uri})")),
            ContentBlock::Resource { resource } => match &resource.text {
                Some(body) => text.push_str(&format!("Resource {}:\n{body}", resource.uri)),
                None => text.push_str(&format!("(binary resource {} omitted)", resource.uri)),
            },
            ContentBlock::Image { .. } => text.push_str("(an image was attached and omitted)"),
            ContentBlock::Audio { .. } => text.push_str("(audio was attached and omitted)"),
        }
    }
    text
}

fn raw_input(arguments: &str) -> Option<Value> {
    if arguments.is_empty() {
        return None;
    }
    Some(serde_json::from_str(arguments).unwrap_or_else(|_| Value::String(arguments.to_string())))
}

fn plan_entries(report: &Value) -> Vec<PlanEntry> {
    report
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|step| {
            let field = |key: &str| step.get(key).and_then(Value::as_str).unwrap_or("");
            PlanEntry {
                content: format!(
                    "{}{}",
                    field("title"),
                    if field("kind") == "changing" {
                        " (changes state)"
                    } else {
                        ""
                    }
                ),
                priority: "medium",
                status: match field("status") {
                    "done" => "completed",
                    "running" => "in_progress",
                    _ => "pending",
                },
            }
        })
        .collect()
}

impl Shared {
    fn send(&self, message: Outgoing) {
        let _ = self.out.send(message);
    }

    fn update(&self, session_id: &str, update: SessionUpdate) {
        let notification = SessionNotification {
            session_id: session_id.to_string(),
            update,
        };
        if let Ok(params) = serde_json::to_value(notification) {
            self.send(Outgoing::notification(method::SESSION_UPDATE, params));
        }
    }

    fn thought(&self, session_id: &str, text: impl Into<String>) {
        let mut text = text.into();
        text.push('\n');
        self.update(
            session_id,
            SessionUpdate::AgentThoughtChunk {
                content: ContentBlock::text(text),
            },
        );
    }

    /// Send a request to the client and wait for its response.
    async fn call(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (sender, receiver) = oneshot::channel();
        lock(&self.pending).insert(id, sender);
        self.send(Outgoing::request(json!(id), method, params));
        receiver
            .await
            .unwrap_or_else(|_| Err(internal("the client went away")))
    }

    fn session(&self, id: &str) -> Result<AgentId, RpcError> {
        lock(&self.sessions)
            .get(id)
            .map(|session| session.thread)
            .ok_or_else(|| invalid_params(format!("unknown session '{id}'")))
    }

    fn settings(&self) -> &AcpSettings {
        &self.config.config.acp
    }

    fn chat(&self, id: &str) -> Result<Arc<AsyncMutex<Chat>>, RpcError> {
        lock(&self.sessions)
            .get(id)
            .map(|session| Arc::clone(&session.chat))
            .ok_or_else(|| invalid_params(format!("unknown session '{id}'")))
    }

    fn provider(&self) -> String {
        lock(&self.provider).clone()
    }

    /// Whether the provider of new sessions is registered with the kernel.
    fn provider_ready(&self) -> bool {
        let provider = self.provider();
        self.kernel
            .connector
            .list_providers()
            .iter()
            .any(|known| known.id == provider)
    }

    /// Whether a provider is usable, reading the configuration again when
    /// none is: `starlings setup` may have written one since the start.
    fn provider_ready_now(&self) -> bool {
        if self.provider_ready() {
            return true;
        }
        let Ok(mut config) = Config::try_load() else {
            return false;
        };
        let _ = crate::providers::complete_for_run(&mut config);
        if crate::providers::provider_from_config(&config).is_none() {
            return false;
        }
        crate::providers::register_providers(&self.kernel, &config);
        *lock(&self.provider) = config.llm_provider;
        self.provider_ready()
    }

    fn auth_required() -> RpcError {
        RpcError::new(
            error_code::AUTH_REQUIRED,
            "no model provider is set up: run `starlings setup`, then authenticate",
        )
    }

    fn auth_methods(&self) -> Vec<AuthMethod> {
        let mut methods = Vec::new();
        if self.provider_ready() {
            methods.push(AuthMethod {
                id: AUTH_CONFIGURED,
                name: format!("Use {}", self.provider()),
                description: "The model provider in the Starlings configuration.".into(),
                kind: None,
                args: Vec::new(),
                meta: None,
            });
        }
        let command = std::env::current_exe()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "starlings".into());
        methods.push(AuthMethod {
            id: AUTH_SETUP,
            name: "Set up a model provider".into(),
            description:
                "Runs `starlings setup` in a terminal: pick a provider, enter its key, choose a model."
                    .into(),
            kind: Some("terminal"),
            args: vec!["setup".into()],
            meta: Some(json!({"terminal-auth": {
                "command": command, "args": ["setup"], "label": "starlings setup",
            }})),
        });
        methods
    }

    fn authenticate(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: AuthenticateParams = params(value)?;
        if ![AUTH_CONFIGURED, AUTH_SETUP].contains(&request.method_id.as_str()) {
            return Err(invalid_params(format!(
                "unknown authentication method '{}'",
                request.method_id
            )));
        }
        if self.provider_ready_now() {
            Ok(json!({}))
        } else {
            Err(Self::auth_required())
        }
    }

    fn initialize(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: InitializeParams = params(value)?;
        self.initialized.store(true, Ordering::SeqCst);
        // The agent speaks version 1; a client that only speaks an older
        // version gets that answer and may close the connection.
        let _ = request.protocol_version;
        // A mode of elicitation is supported when its key is present.
        let forms = request
            .client_capabilities
            .pointer("/elicitation/form")
            .is_some();
        self.forms.store(forms, Ordering::SeqCst);
        serde_json::to_value(InitializeResult {
            protocol_version: PROTOCOL_VERSION,
            agent_capabilities: AgentCapabilities {
                load_session: true,
                prompt_capabilities: PromptCapabilities {
                    image: self.settings().images,
                    audio: false,
                    embedded_context: true,
                },
                session_capabilities: SessionCapabilities::default(),
            },
            agent_info: AgentInfo {
                name: "starlings",
                title: "Starlings",
                version: env!("CARGO_PKG_VERSION"),
            },
            auth_methods: self.auth_methods(),
        })
        .map_err(internal)
    }

    /// The mode of a new session: `[acp] default_mode`, else `auto` when
    /// the agent was started orchestrated, else `direct`.
    fn default_mode(&self) -> (TurnMode, bool) {
        let fallback = if self.config.orchestrate {
            TurnMode::Auto
        } else {
            TurnMode::Direct
        };
        self.settings()
            .default_mode
            .as_deref()
            .and_then(|id| mode_of(id, fallback))
            .unwrap_or((fallback, false))
    }

    /// Track `thread` as a session of this connection.
    fn open(&self, session_id: &str, thread: AgentId) {
        let workspace = self
            .kernel
            .agent_manager
            .get_agent_config(thread)
            .and_then(|config| config.sandbox_config)
            .map(|sandbox| sandbox.workspace_dir);
        let config = self.config.config.clone();
        let (base, dry_run) = self.default_mode();
        let chat_session = crate::slash::Session::new(&config);
        lock(&self.sessions)
            .entry(session_id.to_string())
            .or_insert_with(|| Session {
                thread,
                turn: None,
                base,
                dry_run,
                chat: Arc::new(AsyncMutex::new(Chat {
                    kernel: Arc::clone(&self.kernel),
                    hub: self.hub.clone(),
                    model: configured_model(&config),
                    provider: self
                        .kernel
                        .agent_manager
                        .get_agent_provider(thread)
                        .unwrap_or_else(|| self.provider()),
                    config,
                    thread,
                    orchestrated: base != TurnMode::Direct,
                    dry_run,
                    workspace,
                    voice: Default::default(),
                    session: chat_session,
                })),
            });
    }

    /// The provider's model ids, asked for once per connection and only
    /// when `[acp] list_models` is on.
    async fn model_ids(&self) -> &[String] {
        self.models
            .get_or_init(|| async {
                if !self.settings().list_models
                    || crate::providers::provider_from_config(&self.config.config).is_none()
                {
                    return Vec::new();
                }
                let listing = tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    crate::models::list_models(&self.config.config),
                )
                .await;
                match listing {
                    Ok(Ok(listing)) => listing.models.into_iter().map(|model| model.id).collect(),
                    _ => Vec::new(),
                }
            })
            .await
    }

    /// Modes, models and options of a session.
    async fn state(&self, session_id: &str) -> Result<SessionState, RpcError> {
        let chat = self.chat(session_id)?;
        let mode = lock(&self.sessions)
            .get(session_id)
            .map_or(MODE_DIRECT, Session::mode_id);
        let current = {
            let mut chat = chat.lock().await;
            chat.refresh_model();
            chat.model.clone()
        };
        let mut models = self.model_ids().await.to_vec();
        if !current.is_empty() && !models.contains(&current) {
            models.insert(0, current.clone());
        }
        let mut config_options = vec![ConfigOption {
            id: "mode",
            name: "Mode",
            category: "mode",
            kind: "select",
            current_value: mode.into(),
            options: MODES
                .iter()
                .map(|mode| ConfigOptionValue {
                    value: mode.id.into(),
                    name: mode.name.into(),
                })
                .collect(),
        }];
        if !current.is_empty() {
            config_options.push(ConfigOption {
                id: "model",
                name: "Model",
                category: "model",
                kind: "select",
                current_value: current.clone(),
                options: models
                    .iter()
                    .map(|model| ConfigOptionValue {
                        value: model.clone(),
                        name: model.clone(),
                    })
                    .collect(),
            });
        }
        Ok(SessionState {
            modes: SessionModeState {
                current_mode_id: mode.into(),
                available_modes: MODES.to_vec(),
            },
            models: (!current.is_empty()).then(|| SessionModelState {
                current_model_id: current,
                available_models: models
                    .into_iter()
                    .map(|model| ModelChoice {
                        name: model.clone(),
                        model_id: model,
                    })
                    .collect(),
            }),
            config_options,
        })
    }

    /// Tell the client the session's options as they are now.
    async fn announce_options(&self, session_id: &str) {
        if let Ok(state) = self.state(session_id).await {
            self.update(
                session_id,
                SessionUpdate::ConfigOptionUpdate {
                    config_options: state.config_options,
                },
            );
        }
    }

    async fn set_mode(&self, session_id: &str, mode_id: &str) -> Result<(), RpcError> {
        let chat = self.chat(session_id)?;
        let (base, dry_run) = {
            let mut sessions = lock(&self.sessions);
            let session = sessions
                .get_mut(session_id)
                .ok_or_else(|| invalid_params("unknown session"))?;
            let (base, dry_run) = mode_of(mode_id, session.base)
                .ok_or_else(|| invalid_params(format!("unknown mode '{mode_id}'")))?;
            session.base = base;
            session.dry_run = dry_run;
            (base, dry_run)
        };
        {
            let mut chat = chat.lock().await;
            chat.orchestrated = base != TurnMode::Direct;
            chat.dry_run = dry_run;
        }
        self.update(
            session_id,
            SessionUpdate::CurrentModeUpdate {
                current_mode_id: mode_id.into(),
            },
        );
        self.announce_options(session_id).await;
        Ok(())
    }

    async fn set_model(&self, session_id: &str, model_id: &str) -> Result<(), RpcError> {
        use crate::model_switch::{parse, run, ModelCommand};
        let chat = self.chat(session_id)?;
        // One word: a model id, never a flag of `/model`.
        let command = match parse(&format!("/model {model_id}")) {
            Some(Ok(command @ ModelCommand::Switch { save: false, .. }))
                if model_id.split_whitespace().count() == 1 =>
            {
                command
            }
            _ => {
                return Err(invalid_params(format!(
                    "'{model_id}' does not name a model"
                )))
            }
        };
        {
            let mut chat = chat.lock().await;
            let thread = chat.thread;
            let text = run(
                &self.kernel,
                thread,
                &mut chat.config,
                command,
                &kernel::config::config_file_path(),
            )
            .await;
            if !text.starts_with("Now using") {
                return Err(invalid_params(text));
            }
            chat.provider = chat.config.llm_provider.clone();
            chat.model = configured_model(&chat.config);
        }
        self.announce_options(session_id).await;
        Ok(())
    }

    async fn set_config_option(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: SetConfigOptionParams = params(value)?;
        match request.config_id.as_str() {
            "mode" => self.set_mode(&request.session_id, &request.value).await?,
            "model" => self.set_model(&request.session_id, &request.value).await?,
            other => return Err(invalid_params(format!("unknown option '{other}'"))),
        }
        let state = self.state(&request.session_id).await?;
        Ok(json!({ "configOptions": state.config_options }))
    }

    async fn list_sessions(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: ListSessionsParams = match value {
            None | Some(Value::Null) => ListSessionsParams::default(),
            value => params(value)?,
        };
        let threads = self.hub.threads().await.map_err(internal)?;
        let sessions = crate::commands::sessions(&self.kernel, &threads, AgentId::nil())
            .into_iter()
            .map(|session| SessionInfo {
                session_id: session.thread.to_string(),
                cwd: self
                    .kernel
                    .agent_manager
                    .get_agent_config(session.thread)
                    .and_then(|config| config.sandbox_config)
                    .map(|sandbox| sandbox.workspace_dir.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                title: session.title,
                updated_at: session.updated,
            })
            .filter(|session| {
                request.cwd.as_deref().is_none_or(|cwd| {
                    std::path::Path::new(cwd) == std::path::Path::new(&session.cwd)
                })
            })
            .collect();
        serde_json::to_value(ListSessionsResult { sessions }).map_err(internal)
    }

    /// `session/resume`: attach to a stored session without replaying it.
    async fn resume_session(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: SessionRefParams = params(value)?;
        let thread: AgentId = request
            .session_id
            .parse()
            .map_err(|_| invalid_params("the session id is not a Starlings thread id"))?;
        let info = self
            .hub
            .start_thread(Some(thread), None)
            .await
            .map_err(|error| invalid_params(format!("cannot resume the session: {error}")))?;
        self.open(&info.thread_id, thread);
        serde_json::to_value(self.state(&info.thread_id).await?).map_err(internal)
    }

    /// `session/fork`: a new session with a copy of the conversation.
    async fn fork_session(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: SessionRefParams = params(value)?;
        let thread: AgentId = request
            .session_id
            .parse()
            .map_err(|_| invalid_params("the session id is not a Starlings thread id"))?;
        let info = self
            .hub
            .fork_thread(thread, None)
            .await
            .map_err(|error| invalid_params(format!("cannot fork the session: {error}")))?;
        let fork: AgentId = info.agent_id.parse().map_err(internal)?;
        self.open(&info.thread_id, fork);
        let state = self.state(&info.thread_id).await?;
        serde_json::to_value(NewSessionResult {
            session_id: info.thread_id,
            state,
        })
        .map_err(internal)
    }

    async fn new_session(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: NewSessionParams = params(value)?;
        if !self.provider_ready_now() {
            return Err(Self::auth_required());
        }
        let cwd = std::path::PathBuf::from(&request.cwd);
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err(invalid_params(
                "cwd must be an absolute path to an existing directory",
            ));
        }
        // The kernel's secure sandbox defaults, with the client's directory
        // as the workspace: the agent's file tools are confined to it.
        let mut sandbox = self.kernel.sandbox_manager.default_agent_config();
        sandbox.workspace_dir = cwd;
        let handle = self
            .kernel
            .create_agent_full(AgentConfig {
                name: "acp-agent".into(),
                task: "editor assistant".into(),
                llm_provider: self.provider(),
                permission_profile: self.config.profile.clone(),
                priority: Priority::default(),
                sandbox_config: Some(sandbox),
            })
            .await
            .map_err(internal)?;
        // Sessions in the same repository share project memory.
        let _ = self.kernel.adopt_workspace_project(handle.id);
        let info = self
            .hub
            .start_thread(Some(handle.id), Some("acp session".into()))
            .await
            .map_err(internal)?;
        self.open(&info.thread_id, handle.id);
        let state = self.state(&info.thread_id).await?;
        serde_json::to_value(NewSessionResult {
            session_id: info.thread_id,
            state,
        })
        .map_err(internal)
    }

    async fn load_session(&self, value: Option<Value>) -> Result<Value, RpcError> {
        let request: LoadSessionParams = params(value)?;
        let thread: AgentId = request
            .session_id
            .parse()
            .map_err(|_| invalid_params("the session id is not a Starlings thread id"))?;
        let info = self
            .hub
            .start_thread(Some(thread), None)
            .await
            .map_err(|error| invalid_params(format!("cannot load the session: {error}")))?;
        self.open(&info.thread_id, thread);
        // Replay the conversation so the client can show it.
        let history = self
            .kernel
            .context_manager
            .latest_execution_history(thread)
            .map_err(internal)?;
        for message in history.map(|(_, messages)| messages).unwrap_or_default() {
            if message.content.trim().is_empty() {
                continue;
            }
            let content = ContentBlock::text(message.content);
            match message.role.as_str() {
                "user" => self.update(&info.thread_id, SessionUpdate::UserMessageChunk { content }),
                "assistant" => self.update(
                    &info.thread_id,
                    SessionUpdate::AgentMessageChunk { content },
                ),
                _ => {}
            }
        }
        serde_json::to_value(self.state(&info.thread_id).await?).map_err(internal)
    }

    async fn cancel(&self, value: Option<Value>) {
        let Ok(request) = params::<CancelParams>(value) else {
            return;
        };
        let target = lock(&self.sessions)
            .get(&request.session_id)
            .and_then(|session| Some((session.thread, session.turn.clone()?)));
        if let Some((thread, turn)) = target {
            let _ = self.hub.interrupt_turn(thread, turn).await;
        }
    }

    /// Put a question of the turn to the user: a form where the client
    /// declared `elicitation.form`, else a permission card with one option
    /// per suggested answer and "Skip", which every client can show. `None`
    /// when the user gave no answer.
    async fn ask(
        &self,
        session_id: &str,
        request_id: &str,
        question: &str,
        choices: &[String],
    ) -> Option<String> {
        if self.forms.load(Ordering::SeqCst) {
            let mut answer = json!({"type": "string", "title": "Answer"});
            if !choices.is_empty() {
                answer["enum"] = json!(choices);
            }
            let form = ElicitationParams {
                session_id: session_id.into(),
                mode: "form",
                message: question.into(),
                requested_schema: json!({
                    "type": "object",
                    "properties": {"answer": answer},
                    "required": ["answer"],
                }),
            };
            let result = self
                .call(method::ELICITATION_CREATE, serde_json::to_value(form).ok()?)
                .await
                .ok()?;
            let result: ElicitationResult = serde_json::from_value(result).ok()?;
            return (result.action == "accept")
                .then(|| result.content["answer"].as_str().map(str::to_string))
                .flatten();
        }
        let mut options: Vec<PermissionOption> = choices
            .iter()
            .enumerate()
            .map(|(index, choice)| PermissionOption {
                option_id: format!("{OPTION_CHOICE}{index}"),
                name: choice.clone(),
                kind: PermissionOptionKind::AllowOnce,
            })
            .collect();
        options.push(PermissionOption {
            option_id: OPTION_SKIP.into(),
            name: "Skip".into(),
            kind: PermissionOptionKind::RejectOnce,
        });
        let card = RequestPermissionParams {
            session_id: session_id.into(),
            tool_call: PermissionToolCall {
                tool_call_id: format!("question-{request_id}"),
                title: question.into(),
                kind: ToolKind::Other,
                status: ToolCallStatus::Pending,
                raw_input: Some(json!({"question": question, "choices": choices})),
                content: vec![ToolCallContent::Content {
                    content: ContentBlock::text(question),
                }],
            },
            options,
        };
        let result = self
            .call(
                method::SESSION_REQUEST_PERMISSION,
                serde_json::to_value(card).ok()?,
            )
            .await
            .ok()?;
        match serde_json::from_value::<RequestPermissionResult>(result)
            .ok()?
            .outcome
        {
            PermissionOutcome::Selected { option_id } => option_id
                .strip_prefix(OPTION_CHOICE)?
                .parse::<usize>()
                .ok()
                .and_then(|index| choices.get(index).cloned()),
            PermissionOutcome::Cancelled => None,
        }
    }

    /// Ask the client to permit one call (or one plan) and answer the
    /// turn's request with its decision. Anything but an explicit "allow"
    /// refuses: an error, an unknown option and a cancelled prompt all deny.
    async fn request_permission(
        self: Arc<Self>,
        session_id: String,
        thread: AgentId,
        request: ServerRequest,
        report: Option<Report>,
    ) {
        // A rule the thread's own call may be approved with for the session.
        let session_rule = match &request.body {
            ServerRequestBody::ToolApproval {
                origin: None,
                session_rule,
                ..
            } => session_rule.clone(),
            _ => None,
        };
        let (tool_call, is_plan) = match &request.body {
            ServerRequestBody::ToolApproval {
                call_id,
                tool,
                arguments_summary,
                origin,
                ..
            } => (
                PermissionToolCall {
                    tool_call_id: call_id.clone(),
                    title: match origin {
                        Some(origin) => format!("Run {tool} for {}", origin.label()),
                        None => format!("Run {tool}"),
                    },
                    kind: tool_kind(tool),
                    status: ToolCallStatus::Pending,
                    raw_input: raw_input(arguments_summary),
                    content: Vec::new(),
                },
                false,
            ),
            ServerRequestBody::PlanApproval {
                plan_version,
                prompt,
                ..
            } => (
                PermissionToolCall {
                    tool_call_id: format!("plan-v{plan_version}"),
                    title: format!("Carry out plan version {plan_version}"),
                    kind: ToolKind::Other,
                    status: ToolCallStatus::Pending,
                    raw_input: None,
                    content: vec![ToolCallContent::Content {
                        content: ContentBlock::text(match &report {
                            Some(report) => format!("{}\n{prompt}", render_report(report)),
                            None => prompt.clone(),
                        }),
                    }],
                },
                true,
            ),
            ServerRequestBody::UserQuestion { question, choices } => {
                let text = self
                    .ask(&session_id, &request.request_id, question, choices)
                    .await
                    .unwrap_or_else(|| crate::session::NO_ANSWER.into());
                let _ = self
                    .hub
                    .answer(
                        thread,
                        request.request_id,
                        ServerRequestAnswer::Answer { text },
                    )
                    .await;
                return;
            }
        };
        let mut options = vec![PermissionOption {
            option_id: OPTION_ALLOW.into(),
            name: if is_plan {
                "Approve the plan"
            } else {
                "Allow once"
            }
            .into(),
            kind: PermissionOptionKind::AllowOnce,
        }];
        if session_rule.is_some() {
            options.push(PermissionOption {
                option_id: OPTION_ALLOW_SESSION.into(),
                name: "Allow for this session".into(),
                kind: PermissionOptionKind::AllowAlways,
            });
        }
        options.push(PermissionOption {
            option_id: OPTION_REJECT.into(),
            name: if is_plan { "Reject the plan" } else { "Reject" }.into(),
            kind: PermissionOptionKind::RejectOnce,
        });
        let permission = RequestPermissionParams {
            session_id,
            tool_call,
            options,
        };
        let outcome = match serde_json::to_value(permission) {
            Ok(value) => self
                .call(method::SESSION_REQUEST_PERMISSION, value)
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<RequestPermissionResult>(value).ok())
                .map(|result| result.outcome),
            Err(_) => None,
        };
        let chosen = match &outcome {
            Some(PermissionOutcome::Selected { option_id }) => option_id.as_str(),
            _ => "",
        };
        let session = session_rule.filter(|_| chosen == OPTION_ALLOW_SESSION);
        let answer = match (is_plan, chosen == OPTION_ALLOW, session) {
            (_, true, _) => ServerRequestAnswer::Approve,
            (false, false, Some(offer)) => ServerRequestAnswer::ApproveSession {
                rule: crate::session::session_rule_request(&offer, ""),
                approved_by: String::new(),
            },
            (false, false, None) => ServerRequestAnswer::Deny {
                reason: Some(
                    match outcome {
                        Some(PermissionOutcome::Selected { .. }) => "the user rejected the call",
                        Some(PermissionOutcome::Cancelled) => "the prompt was cancelled",
                        None => "the client did not answer the permission request",
                    }
                    .into(),
                ),
            },
            // A cancelled prompt leaves the plan waiting; its turn is being
            // interrupted and the run stays saved.
            (true, false, _) if outcome == Some(PermissionOutcome::Cancelled) => return,
            (true, false, _) => ServerRequestAnswer::Reject,
        };
        // A request that was resolved meanwhile (timeout, interrupt) refuses
        // the answer; there is nothing more to do then.
        let _ = self.hub.answer(thread, request.request_id, answer).await;
    }

    async fn prompt(self: Arc<Self>, value: Option<Value>) -> Result<Value, RpcError> {
        let request: PromptParams = params(value)?;
        let session_id = request.session_id.clone();
        let thread = self.session(&session_id)?;
        let (blocks, mut images) = if self.settings().images {
            prompt_images(request.prompt)
        } else {
            (request.prompt, Vec::new())
        };
        let mut text = prompt_text(&blocks);
        let reply = |text: String| {
            self.update(
                &session_id,
                SessionUpdate::AgentMessageChunk {
                    content: ContentBlock::text(text),
                },
            );
        };
        let done = || {
            serde_json::to_value(PromptResult {
                stop_reason: schema::StopReason::EndTurn,
            })
            .map_err(internal)
        };
        if let Some(answer) = self.command(&session_id, thread, text.trim()).await {
            reply(answer);
            return done();
        }
        match self.chat_command(&session_id, thread, text.trim()).await {
            Some(Served::Reply(answer)) => {
                reply(answer);
                return done();
            }
            Some(Served::Turn(shown, input)) => {
                reply(shown);
                text = input;
            }
            None => {}
        }
        let (base, dry_run) = lock(&self.sessions)
            .get(&session_id)
            .map_or((TurnMode::Direct, false), |session| {
                (session.base, session.dry_run)
            });
        // Dry run and images apply to direct turns.
        let mut mode = if dry_run { TurnMode::Direct } else { base };
        if !images.is_empty() {
            match mode {
                TurnMode::Auto => mode = TurnMode::Direct,
                TurnMode::Orchestrate => {
                    text.push_str(&format!(
                        "\n({} image(s) were attached and omitted: a planned run works from text)",
                        images.len()
                    ));
                    images.clear();
                }
                TurnMode::Direct => {}
            }
        }
        let attachments = kernel::conversation::turn_images(&images)
            .map_err(|error| invalid_params(error.message))?;
        if text.trim().is_empty() && attachments.is_empty() && mode == TurnMode::Direct {
            return Err(invalid_params("the prompt has no text"));
        }
        let client = ClientCapabilities {
            user_questions: self.settings().questions,
            tool_approvals: true,
            plan_approvals: true,
        };
        let mut turn = self
            .hub
            .start_local_turn_images(thread, text, mode, client, dry_run, attachments)
            .await
            .map_err(|error| RpcError::new(error_code::INVALID_REQUEST, error.to_string()))?;
        if let Some(session) = lock(&self.sessions).get_mut(&session_id) {
            session.turn = Some(turn.turn_id().to_string());
        }
        let mut streamed = false;
        // Sub-agent tool call id by plan step, while the sub-agent runs.
        let mut subagents: HashMap<String, String> = HashMap::new();
        let mut report: Option<Report> = None;
        let mut failure: Option<String> = None;
        while let Some(event) = turn.next().await {
            let item = match event {
                LocalEvent::Request(request) => {
                    tokio::spawn(Arc::clone(&self).request_permission(
                        session_id.clone(),
                        thread,
                        request,
                        report.clone(),
                    ));
                    continue;
                }
                LocalEvent::Item(item) => item,
            };
            match item {
                TurnItem::AgentMessageDelta { delta } => {
                    streamed = true;
                    self.update(
                        &session_id,
                        SessionUpdate::AgentMessageChunk {
                            content: ContentBlock::text(delta),
                        },
                    );
                }
                TurnItem::AgentMessage { content } => {
                    // The complete message repeats what was streamed.
                    if !streamed && !content.is_empty() {
                        self.update(
                            &session_id,
                            SessionUpdate::AgentMessageChunk {
                                content: ContentBlock::text(content),
                            },
                        );
                    }
                    streamed = false;
                }
                TurnItem::Reasoning { text } => self.thought(&session_id, text),
                TurnItem::ToolCallStarted {
                    call_id,
                    name,
                    arguments,
                    ..
                } => self.update(
                    &session_id,
                    SessionUpdate::ToolCall {
                        tool_call_id: call_id,
                        title: name.clone(),
                        kind: tool_kind(&name),
                        status: ToolCallStatus::InProgress,
                        raw_input: raw_input(&arguments),
                    },
                ),
                TurnItem::ToolCallCompleted {
                    call_id,
                    decision,
                    reason,
                    result_preview,
                    error,
                    ..
                } => {
                    let allowed = decision == "allowed" && error.is_none();
                    let text = if allowed {
                        result_preview
                    } else if let Some(error) = error {
                        format!("failed: {error}")
                    } else {
                        format!(
                            "{decision}{}",
                            reason.map(|r| format!(": {r}")).unwrap_or_default()
                        )
                    };
                    self.update(
                        &session_id,
                        SessionUpdate::ToolCallUpdate {
                            tool_call_id: call_id,
                            status: if allowed {
                                ToolCallStatus::Completed
                            } else {
                                ToolCallStatus::Failed
                            },
                            content: if text.is_empty() {
                                Vec::new()
                            } else {
                                vec![ToolCallContent::Content {
                                    content: ContentBlock::text(text),
                                }]
                            },
                        },
                    );
                }
                TurnItem::Report { report: value } => {
                    let entries = plan_entries(&value);
                    report = serde_json::from_value(value).ok();
                    if !entries.is_empty() {
                        self.update(&session_id, SessionUpdate::Plan { entries });
                    }
                }
                // A sub-agent is shown as a tool call of kind `think` that
                // lasts as long as it runs.
                TurnItem::SubagentStarted {
                    step_id,
                    role,
                    agent_id,
                    read_only,
                } => {
                    let tool_call_id = format!("subagent-{agent_id}");
                    subagents.insert(step_id.clone(), tool_call_id.clone());
                    self.update(
                        &session_id,
                        SessionUpdate::ToolCall {
                            tool_call_id,
                            title: format!("{role} sub-agent on step {step_id}"),
                            kind: ToolKind::Think,
                            status: ToolCallStatus::InProgress,
                            raw_input: Some(json!({
                                "step": step_id, "role": role, "read_only": read_only,
                            })),
                        },
                    );
                }
                TurnItem::SubagentFinished {
                    step_id,
                    status,
                    summary,
                    ..
                } => {
                    if let Some(tool_call_id) = subagents.remove(&step_id) {
                        self.update(
                            &session_id,
                            SessionUpdate::ToolCallUpdate {
                                tool_call_id,
                                status: if status == "done" {
                                    ToolCallStatus::Completed
                                } else {
                                    ToolCallStatus::Failed
                                },
                                content: vec![ToolCallContent::Content {
                                    content: ContentBlock::text(format!("{status}: {summary}")),
                                }],
                            },
                        );
                    }
                }
                TurnItem::Error { message, .. } => failure = Some(message),
                TurnItem::TurnCompleted { .. } => {}
                other => {
                    if let Some(line) = crate::session::render_item(&other) {
                        self.thought(&session_id, line.trim_start().to_string());
                    }
                }
            }
        }
        if let Some(session) = lock(&self.sessions).get_mut(&session_id) {
            session.turn = None;
        }
        let stop_reason = match turn.outcome().map(|outcome| outcome.stop_reason) {
            Some(StopReason::Interrupted) => schema::StopReason::Cancelled,
            Some(StopReason::Failed) | None => {
                return Err(internal(
                    failure.unwrap_or_else(|| "the turn failed".into()),
                ))
            }
            // A plan left waiting or rejected ends the turn normally: the
            // report or the rejection was sent as the agent's message.
            Some(StopReason::Completed | StopReason::AwaitingApproval | StopReason::Rejected) => {
                schema::StopReason::EndTurn
            }
        };
        serde_json::to_value(PromptResult { stop_reason }).map_err(internal)
    }

    /// Serve a prompt that is one of the chat's commands (`/model`,
    /// `/compress`, `/status`, ...) with the chat's own code; `None` for any
    /// other prompt.
    async fn chat_command(&self, session_id: &str, thread: AgentId, text: &str) -> Option<Served> {
        if !self.settings().chat_commands {
            return None;
        }
        let name = text.split_whitespace().next()?.strip_prefix('/')?;
        if NOT_OVER_ACP.contains(&name) {
            return Some(Served::Reply(format!(
                "/{name} is not a session command here: open, switch and close sessions in the editor.\n"
            )));
        }
        if !CHAT_ALIASES.contains(&name) && !chat_commands().any(|(known, ..)| known == name) {
            return None;
        }
        let chat = self.chat(session_id).ok()?;
        let outcome = {
            let mut chat = chat.lock().await;
            let outcome = chat.run(text).await?;
            if chat.thread != thread {
                // The session stays on its own thread.
                chat.thread = thread;
            }
            outcome
        };
        if name == "model" {
            self.announce_options(session_id).await;
        }
        let mut shown = outcome.lines.join("\n");
        shown.push('\n');
        Some(match outcome.effect {
            Effect::Turn(input) => Served::Turn(shown, input),
            Effect::Pick(sessions) => Served::Reply(
                sessions
                    .iter()
                    .map(|session| format!("{} {}\n", session.thread, session.title))
                    .collect(),
            ),
            Effect::None | Effect::Exit | Effect::Switched { .. } | Effect::Client(_) => {
                Served::Reply(shown)
            }
        })
    }

    /// Serve a prompt that is one of [`COMMANDS`]; `None` for any other
    /// prompt, which goes to the agent.
    async fn command(&self, session_id: &str, thread: AgentId, text: &str) -> Option<String> {
        use crate::rewind::{parse, render_checkpoints, render_report, RewindCommand};
        use kernel::file_checkpoints::RewindOptions;
        let mut words = text.split_whitespace();
        let name = words.next()?.strip_prefix('/')?;
        let rest: Vec<&str> = words.collect();
        let failed = |error: kernel::conversation::ConversationError| format!("Refused: {error}\n");
        Some(match name {
            "checkpoints" | "rewind" | "undo" => match parse(text) {
                Ok(None) => return None,
                Err(usage) => format!("{usage}\n"),
                Ok(Some(RewindCommand::List)) => match self.hub.thread_checkpoints(thread).await {
                    Ok(checkpoints) => render_checkpoints(&checkpoints),
                    Err(error) => failed(error),
                },
                Ok(Some(RewindCommand::Undo { force })) => match self
                    .hub
                    .undo_thread(
                        thread,
                        RewindOptions {
                            force,
                            preview: false,
                        },
                    )
                    .await
                {
                    Ok(report) => render_report(&report),
                    Err(error) => failed(error),
                },
                Ok(Some(RewindCommand::Rewind { to, scope, force })) => match self
                    .hub
                    .rewind_thread(
                        thread,
                        to,
                        scope,
                        RewindOptions {
                            force,
                            preview: false,
                        },
                    )
                    .await
                {
                    Ok(report) => render_report(&report),
                    Err(error) => failed(error),
                },
            },
            "dry-run" => {
                let mut sessions = lock(&self.sessions);
                let session = sessions.get_mut(session_id)?;
                match rest.as_slice() {
                    [] => session.dry_run = !session.dry_run,
                    ["on"] => session.dry_run = true,
                    ["off"] => session.dry_run = false,
                    _ => return Some("Use: /dry-run [on|off]\n".into()),
                }
                let dry_run = session.dry_run;
                let mode = session.mode_id();
                drop(sessions);
                self.update(
                    session_id,
                    SessionUpdate::CurrentModeUpdate {
                        current_mode_id: mode.into(),
                    },
                );
                if dry_run {
                    "Dry run on: changing tool calls are judged, not executed.\n".into()
                } else {
                    "Dry run off.\n".into()
                }
            }
            "receipt" if rest.len() <= 1 => {
                crate::session::receipt_report(&self.kernel, thread, rest.first().copied())
            }
            "skills" if rest.is_empty() => match self.hub.thread_skills(thread).await {
                Ok(skills) => render_skills(&skills),
                Err(error) => failed(error),
            },
            "skill" => match rest.as_slice() {
                [action @ ("enable" | "disable"), name, scope @ ..] if scope.len() <= 1 => {
                    match self
                        .hub
                        .set_thread_skill(
                            thread,
                            *name,
                            scope.first().map(|scope| (*scope).to_string()),
                            *action == "enable",
                        )
                        .await
                    {
                        Ok(skill) => render_skills(&[skill]),
                        Err(error) => failed(error),
                    }
                }
                _ => "Use: /skill enable|disable NAME [SCOPE]\n".into(),
            },
            _ => return None,
        })
    }

    async fn request(self: Arc<Self>, id: Value, name: String, value: Option<Value>) {
        if name != method::INITIALIZE && !self.initialized.load(Ordering::SeqCst) {
            self.send(Outgoing::error(
                id,
                RpcError::new(error_code::INVALID_REQUEST, "initialize first"),
            ));
            return;
        }
        let opened = matches!(name.as_str(), method::SESSION_LOAD | method::SESSION_RESUME)
            .then(|| params::<SessionRefParams>(value.clone()).ok())
            .flatten()
            .map(|request| request.session_id);
        let result = match name.as_str() {
            method::INITIALIZE => self.initialize(value),
            method::AUTHENTICATE => self.authenticate(value),
            method::SESSION_NEW => self.new_session(value).await,
            method::SESSION_LOAD => self.load_session(value).await,
            method::SESSION_LIST => self.list_sessions(value).await,
            method::SESSION_RESUME => self.resume_session(value).await,
            method::SESSION_FORK => self.fork_session(value).await,
            method::SESSION_SET_MODE => match params::<SetModeParams>(value) {
                Ok(request) => self
                    .set_mode(&request.session_id, &request.mode_id)
                    .await
                    .map(|()| json!({})),
                Err(error) => Err(error),
            },
            method::SESSION_SET_MODEL => match params::<SetModelParams>(value) {
                Ok(request) => self
                    .set_model(&request.session_id, &request.model_id)
                    .await
                    .map(|()| json!({})),
                Err(error) => Err(error),
            },
            method::SESSION_SET_CONFIG_OPTION => self.set_config_option(value).await,
            method::SESSION_PROMPT => Arc::clone(&self).prompt(value).await,
            other => Err(RpcError::new(
                error_code::METHOD_NOT_FOUND,
                format!("unknown method '{other}'"),
            )),
        };
        // A session the client opened is told its slash commands once the
        // client knows the session id.
        let announce = match (&result, name.as_str()) {
            (Ok(result), method::SESSION_NEW | method::SESSION_FORK) => {
                result["sessionId"].as_str().map(str::to_string)
            }
            (Ok(_), method::SESSION_LOAD | method::SESSION_RESUME) => opened,
            _ => None,
        };
        self.send(match result {
            Ok(result) => Outgoing::result(id, result),
            Err(error) => Outgoing::error(id, error),
        });
        if let Some(session_id) = announce {
            self.update(
                &session_id,
                available_commands(self.settings().chat_commands),
            );
        }
    }
}

/// Serve ACP over `reader` and `writer` until the client closes its side.
///
/// Messages are JSON-RPC 2.0, one per line. Running prompts are interrupted
/// when the client goes away.
pub async fn serve<R, W>(
    hub: ConversationHub,
    kernel: Arc<AgentKernelImpl>,
    config: AcpConfig,
    reader: R,
    mut writer: W,
) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, mut outgoing) = mpsc::unbounded_channel::<Outgoing>();
    let shared = Arc::new(Shared {
        hub,
        kernel,
        forms: AtomicBool::new(false),
        provider: Mutex::new(config.provider.clone()),
        models: tokio::sync::OnceCell::new(),
        config,
        out,
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(0),
        sessions: Mutex::new(HashMap::new()),
        initialized: AtomicBool::new(false),
    });
    let write_task = tokio::spawn(async move {
        while let Some(message) = outgoing.recv().await {
            let Ok(mut line) = serde_json::to_vec(&message) else {
                continue;
            };
            line.push(b'\n');
            if writer.write_all(&line).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut reader)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if read == 0 {
            break;
        }
        if line.len() > MAX_LINE_BYTES {
            shared.send(Outgoing::error(
                Value::Null,
                RpcError::new(error_code::INVALID_REQUEST, "the message is too long"),
            ));
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let message: Incoming = match serde_json::from_slice(&line) {
            Ok(message) => message,
            Err(error) => {
                shared.send(Outgoing::error(
                    Value::Null,
                    RpcError::new(error_code::PARSE_ERROR, error.to_string()),
                ));
                continue;
            }
        };
        match (message.id, message.method) {
            // A request. Each runs on its own task so a long prompt does not
            // stop the agent from reading cancellations and permission
            // answers.
            (Some(id), Some(name)) => {
                tokio::spawn(Arc::clone(&shared).request(id, name, message.params));
            }
            // A notification.
            (None, Some(name)) => {
                if name == method::SESSION_CANCEL {
                    shared.cancel(message.params).await;
                }
            }
            // A response to one of the agent's requests.
            (Some(id), None) => {
                let sender = id.as_u64().and_then(|id| lock(&shared.pending).remove(&id));
                if let Some(sender) = sender {
                    let _ = sender.send(match message.error {
                        Some(error) => Err(error),
                        None => Ok(message.result.unwrap_or(Value::Null)),
                    });
                }
            }
            (None, None) => shared.send(Outgoing::error(
                Value::Null,
                RpcError::new(error_code::INVALID_REQUEST, "not a JSON-RPC message"),
            )),
        }
    }

    // The client is gone: stop what it started and fail what waits on it.
    let running: Vec<(AgentId, String)> = lock(&shared.sessions)
        .values()
        .filter_map(|session| Some((session.thread, session.turn.clone()?)))
        .collect();
    for (thread, turn) in running {
        let _ = shared.hub.interrupt_turn(thread, turn).await;
    }
    lock(&shared.pending).clear();
    drop(shared);
    let _ = write_task.await;
    Ok(())
}
