//! The HTTP API server: OpenAI-compatible routes (`/v1/chat/completions`,
//! `/v1/responses`, `/v1/models`) and a REST API for sessions and scheduled
//! jobs, served by `starlings serve`, by `starlings gateway` and by
//! `starlings-server`.
//!
//! Every request is a turn on the conversation hub, so it runs the agent
//! loop with its tools, budgets, receipts and the syscall gate, exactly as
//! a turn typed into the terminal does. A request carries
//! `Authorization: Bearer KEY`. See `docs/API_SERVER.md`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gateway::Gateway;
use harness_server::ConversationHub;
use kernel::config::Config;
use kernel::connector::{AgentConnector, StandardMessage};
use kernel::conversation::{
    ClientCapabilities, ConversationCaller, ConversationHost, StopReason, TurnFrame, TurnImage,
    TurnItem, TurnMode, TurnOpen, TurnUsage,
};
use kernel::{AgentConfig, AgentId, AgentKernelImpl, Priority};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

pub mod http;
mod openai;
mod rest;
mod store;

use http::{ApiError, Request, Response, Sse};
pub(crate) use store::private_dir;
use store::Store;

/// The address `starlings serve` listens on when none is configured.
pub const DEFAULT_BIND: &str = "127.0.0.1:7790";
/// The environment variable the key is read from by default.
pub const KEY_ENV: &str = "STARLINGS_API_KEY";
/// The header that names the conversation a request continues, and that
/// every response carries.
pub const SESSION_HEADER: &str = "x-starlings-session-id";

/// The `[api_server]` table of the configuration file.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiSettings {
    /// Serve the API from `starlings gateway` and `starlings-server` too.
    pub enabled: bool,
    /// Address to listen on.
    pub bind: String,
    /// Environment variable that holds the key.
    pub key_env: String,
    /// The key itself. Prefer `key_env`; with neither, a key is generated
    /// once and kept in the data directory.
    pub key: Option<String>,
    /// Allow an address that is not loopback. The API has no TLS of its
    /// own: put it behind a proxy that does.
    pub allow_remote: bool,
    /// Browser origins allowed to call the API (`"*"` for any).
    pub cors_origins: Vec<String>,
    /// The model name the API answers to besides the configured model.
    pub model_name: String,
    /// Switch the configured provider's model when a request names another
    /// model the provider lists (or `provider:model`). The switch applies
    /// to every conversation on that provider.
    pub honor_model: bool,
    /// List the provider's models in `/v1/models`.
    pub list_provider_models: bool,
    /// Continue the conversation a chat-completions request repeats the
    /// opening of, instead of starting a new one for every request.
    pub session_reuse: bool,
    /// How a stream reports tool calls: `none`, `comment` (lines every
    /// client ignores) or `event` (`starlings.tool` events).
    pub tool_progress: String,
    /// Seconds between keep-alive comments of a stream; 0 for none.
    pub heartbeat_seconds: u64,
    /// Largest request body in bytes; 0 for no limit.
    pub max_body_bytes: usize,
    /// Stored responses kept; 0 keeps all.
    pub max_stored_responses: usize,
    /// Stop a streamed turn when its client goes away.
    pub interrupt_on_disconnect: bool,
    /// Permission profile of conversations the API starts; the
    /// configuration's `permission_profile` when unset.
    pub permission_profile: Option<String>,
    /// How `/v1` turns run: `direct`, `auto` or `orchestrate`.
    pub mode: String,
    /// Working directory of conversations the API starts; the directory
    /// the server was started in when unset.
    pub workspace: Option<PathBuf>,
    /// Run scheduled jobs in `starlings serve`.
    pub jobs: bool,
}

impl Default for ApiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: DEFAULT_BIND.into(),
            key_env: KEY_ENV.into(),
            key: None,
            allow_remote: false,
            cors_origins: Vec::new(),
            model_name: "starlings".into(),
            honor_model: false,
            list_provider_models: true,
            session_reuse: true,
            tool_progress: "comment".into(),
            heartbeat_seconds: 15,
            max_body_bytes: 64 * 1024 * 1024,
            max_stored_responses: 0,
            interrupt_on_disconnect: true,
            permission_profile: None,
            mode: "direct".into(),
            workspace: None,
            jobs: true,
        }
    }
}

impl ApiSettings {
    /// Read `[api_server]` from the configuration file at `path`. A missing
    /// file or table gives the defaults.
    pub fn load(path: &Path) -> Result<Self, String> {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Ok(Self::default());
        };
        Self::parse(&text)
    }

    /// Read `[api_server]` from configuration text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table =
            toml::from_str(text).map_err(|error| format!("the configuration file: {error}"))?;
        let settings: Self = match table.get("api_server") {
            Some(value) => value
                .clone()
                .try_into()
                .map_err(|error| format!("[api_server]: {error}"))?,
            None => Self::default(),
        };
        if !matches!(
            settings.tool_progress.as_str(),
            "none" | "comment" | "event"
        ) {
            return Err("[api_server] tool_progress is one of: none, comment, event".into());
        }
        settings.turn_mode()?;
        Ok(settings)
    }

    fn turn_mode(&self) -> Result<TurnMode, String> {
        match self.mode.as_str() {
            "direct" => Ok(TurnMode::Direct),
            "auto" => Ok(TurnMode::Auto),
            "orchestrate" => Ok(TurnMode::Orchestrate),
            _ => Err("[api_server] mode is one of: direct, auto, orchestrate".into()),
        }
    }
}

/// Whether `address` names a loopback interface.
pub fn is_loopback_bind(address: &str) -> bool {
    crate::app::web::loopback_host(address)
}

/// A turn to run.
pub(crate) struct TurnInput {
    pub thread: AgentId,
    pub input: String,
    pub images: Vec<TurnImage>,
    pub mode: TurnMode,
    pub client: ClientCapabilities,
}

/// A turn in progress.
pub(crate) struct RunningTurn {
    pub thread: AgentId,
    pub turn_id: String,
    frames: mpsc::Receiver<TurnFrame>,
    done: bool,
}

impl RunningTurn {
    /// The next item; `None` after `turn_completed`.
    pub async fn next(&mut self) -> Option<TurnItem> {
        if self.done {
            return None;
        }
        let frame = self.frames.recv().await?;
        self.done = frame.item.is_terminal();
        Some(frame.item)
    }
}

/// What a turn did, gathered from its items.
#[derive(Default)]
pub(crate) struct TurnLog {
    pub content: String,
    pub stop_reason: Option<StopReason>,
    pub usage: TurnUsage,
    pub receipt_id: Option<String>,
    /// The last `error` item: code and message.
    pub error: Option<(String, String)>,
    /// One entry per finished tool call.
    pub tools: Vec<Value>,
}

impl TurnLog {
    pub fn observe(&mut self, item: &TurnItem) {
        match item {
            TurnItem::ToolCallCompleted {
                call_id,
                name,
                decision,
                reason,
                duration_ms,
                error,
                ..
            } => self.tools.push(json!({
                "call_id": call_id,
                "name": name,
                "decision": decision,
                "reason": reason,
                "duration_ms": duration_ms,
                "error": error,
            })),
            TurnItem::Error { code, message, .. } => {
                self.error = Some((code.clone(), message.clone()));
            }
            TurnItem::TurnCompleted {
                stop_reason,
                content,
                usage,
                receipt_id,
            } => {
                self.stop_reason = Some(*stop_reason);
                self.content = content.clone();
                self.usage = *usage;
                self.receipt_id = receipt_id.clone();
            }
            _ => {}
        }
    }

    /// Whether the turn produced an answer.
    pub fn succeeded(&self) -> bool {
        matches!(
            self.stop_reason,
            Some(StopReason::Completed | StopReason::AwaitingApproval | StopReason::Rejected)
        )
    }

    /// The error to report for a turn that did not.
    pub fn failure(&self) -> ApiError {
        let message = match (&self.error, self.stop_reason) {
            (Some((_, message)), _) => message.clone(),
            (None, Some(StopReason::Interrupted)) => "the turn was interrupted".into(),
            (None, _) => "the turn ended without an answer".into(),
        };
        let provider = self
            .error
            .as_ref()
            .is_some_and(|(code, _)| code.contains("provider"));
        ApiError::new(if provider { 502 } else { 500 }, "server_error", message)
    }

    pub fn stop_reason_text(&self) -> String {
        self.stop_reason
            .and_then(|reason| serde_json::to_value(reason).ok())
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "failed".into())
    }
}

/// The connection of one request, for the answer.
pub(crate) struct Conn {
    stream: TcpStream,
    extra: Vec<(String, String)>,
}

impl Conn {
    pub fn header(&mut self, name: &str, value: impl Into<String>) {
        self.extra.push((name.into(), value.into()));
    }

    pub async fn respond(mut self, response: impl Into<Response>) {
        let _ = http::write_response(&mut self.stream, response.into(), &self.extra).await;
    }

    pub async fn reply(self, result: Result<Value, ApiError>) {
        match result {
            Ok(body) => self.respond(Response::ok(body)).await,
            Err(error) => self.respond(error).await,
        }
    }

    pub async fn sse(self) -> Sse {
        Sse::start(self.stream, &self.extra).await
    }
}

/// The API server of one process.
pub struct ApiServer {
    pub(crate) kernel: Arc<AgentKernelImpl>,
    pub(crate) hub: ConversationHub,
    pub(crate) config: Mutex<Config>,
    pub(crate) config_path: PathBuf,
    pub(crate) settings: ApiSettings,
    pub(crate) store: Store,
    pub(crate) gateway: Option<Arc<Gateway>>,
    pub(crate) started: Instant,
    key: String,
    key_generated: bool,
    workspace: Option<PathBuf>,
    opened: Mutex<HashSet<AgentId>>,
    pub(crate) provider_models: tokio::sync::Mutex<Option<Vec<String>>>,
}

fn resolve_key(settings: &ApiSettings, dir: &Path) -> Result<(String, bool), String> {
    resolve_key_in(settings.key.as_deref(), &settings.key_env, dir)
}

/// The key from `key_env`, else `key`, else the one kept in `dir/key`,
/// else a new one written there (owner-only). `true` when it was generated
/// now.
pub(crate) fn resolve_key_in(
    key: Option<&str>,
    key_env: &str,
    dir: &Path,
) -> Result<(String, bool), String> {
    if let Some(key) = std::env::var(key_env)
        .ok()
        .or_else(|| key.map(str::to_string))
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
    {
        return Ok((key, false));
    }
    let path = dir.join("key");
    if let Ok(key) = std::fs::read_to_string(&path) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return Ok((key, false));
        }
    }
    let key = format!("sk-starlings-{}", crate::app::web::new_token());
    store::private_dir(dir)
        .and_then(|()| store::write_private(&path, key.as_bytes()))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((key, true))
}

impl ApiServer {
    /// Build the server on a booted kernel and its hub. `gateway` runs
    /// scheduled jobs on request (`POST /api/jobs/{id}/run`).
    pub fn new(
        kernel: Arc<AgentKernelImpl>,
        hub: ConversationHub,
        config: Config,
        config_path: PathBuf,
        settings: ApiSettings,
        gateway: Option<Arc<Gateway>>,
    ) -> Result<Arc<Self>, String> {
        settings.turn_mode()?;
        let store = Store::open(&config.data_dir, settings.max_stored_responses)?;
        let (key, key_generated) = resolve_key(&settings, store.dir())?;
        let workspace = settings
            .workspace
            .clone()
            .or_else(|| std::env::current_dir().ok());
        Ok(Arc::new(Self {
            kernel,
            hub,
            config: Mutex::new(config),
            config_path,
            settings,
            store,
            gateway,
            started: Instant::now(),
            key,
            key_generated,
            workspace,
            opened: Mutex::new(HashSet::new()),
            provider_models: tokio::sync::Mutex::new(None),
        }))
    }

    /// The key requests must carry.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Whether the key was generated by this start (print it once).
    pub fn key_generated(&self) -> bool {
        self.key_generated
    }

    pub(crate) fn config(&self) -> Config {
        self.config.lock().expect("config lock").clone()
    }

    /// The model the API answers with when a request names none.
    pub(crate) fn model(&self) -> String {
        crate::commands::configured_model(&self.config())
    }

    pub(crate) fn turn_mode(&self) -> TurnMode {
        self.settings.turn_mode().unwrap_or_default()
    }

    /// Serve until the listener fails.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let _ = stream.set_nodelay(true);
            let server = Arc::clone(&self);
            tokio::spawn(async move { server.handle(stream).await });
        }
    }

    fn cors(&self, request: &Request) -> Vec<(String, String)> {
        let Some(origin) = request.header("origin") else {
            return Vec::new();
        };
        let any = self
            .settings
            .cors_origins
            .iter()
            .any(|allowed| allowed == "*");
        if !any
            && !self
                .settings
                .cors_origins
                .iter()
                .any(|allowed| allowed == origin)
        {
            return Vec::new();
        }
        vec![
            (
                "Access-Control-Allow-Origin".into(),
                if any { "*".into() } else { origin.to_string() },
            ),
            ("Vary".into(), "Origin".into()),
            (
                "Access-Control-Allow-Methods".into(),
                "GET, POST, PATCH, DELETE, OPTIONS".into(),
            ),
            (
                "Access-Control-Allow-Headers".into(),
                "Authorization, Content-Type, X-Api-Key, X-Starlings-Session-Id".into(),
            ),
            (
                "Access-Control-Expose-Headers".into(),
                "X-Starlings-Session-Id".into(),
            ),
            ("Access-Control-Max-Age".into(), "600".into()),
        ]
    }

    async fn handle(self: Arc<Self>, mut stream: TcpStream) {
        let request = match http::read_request(&mut stream, self.settings.max_body_bytes).await {
            Ok(request) => request,
            Err(http::ReadError::Closed) => return,
            Err(http::ReadError::Malformed) => {
                let error = ApiError::invalid("malformed request");
                let _ = http::write_response(&mut stream, error.into(), &[]).await;
                return;
            }
            Err(http::ReadError::TooLarge) => {
                let error = ApiError::new(
                    413,
                    "invalid_request_error",
                    "the request body is larger than [api_server] max_body_bytes",
                );
                let _ = http::write_response(&mut stream, error.into(), &[]).await;
                return;
            }
        };
        let conn = Conn {
            extra: self.cors(&request),
            stream,
        };
        if request.method == "OPTIONS" {
            return conn.respond(Response::empty(204)).await;
        }
        let segments: Vec<&str> = request
            .path
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let open = matches!(
            (request.method.as_str(), segments.as_slice()),
            ("GET", ["health"] | ["v1", "health"])
        );
        if !open
            && !request
                .token()
                .is_some_and(|token| crate::app::web::same_secret(token, &self.key))
        {
            return conn.respond(ApiError::unauthorized()).await;
        }
        self.route(&request, &segments, conn).await;
    }

    async fn route(self: &Arc<Self>, request: &Request, segments: &[&str], conn: Conn) {
        match (request.method.as_str(), segments) {
            ("GET", ["health"] | ["v1", "health"]) => {
                conn.reply(Ok(json!({"status": "ok"}))).await;
            }
            ("GET", ["health", "detailed"]) => conn.reply(rest::health(self).await).await,
            ("GET", ["v1", "models"]) => conn.reply(openai::models(self).await).await,
            ("GET", ["v1", "models", model]) => conn.reply(openai::model(self, model).await).await,
            ("GET", ["v1", "capabilities"]) => conn.reply(Ok(rest::capabilities(self))).await,
            ("GET", ["v1", "skills"]) => conn.reply(rest::skills(self)).await,
            ("GET", ["v1", "toolsets"]) => conn.reply(Ok(rest::toolsets(self))).await,
            ("POST", ["v1", "chat", "completions"]) => {
                openai::chat_completions(self, request, conn).await;
            }
            ("POST", ["v1", "responses"]) => openai::responses(self, request, conn).await,
            ("GET", ["v1", "responses", id]) => conn.reply(openai::get_response(self, id)).await,
            ("DELETE", ["v1", "responses", id]) => {
                conn.reply(openai::delete_response(self, id)).await;
            }
            (_, ["api", "sessions", ..]) => {
                rest::sessions(self, request, &segments[2..], conn).await
            }
            (_, ["api", "jobs", ..]) => {
                conn.reply(rest::jobs(self, request, &segments[2..]).await)
                    .await;
            }
            ("POST", ["api", "cron", "fire"]) => conn.reply(rest::fire_jobs(self).await).await,
            (_, ["v1", ..] | ["api", ..] | ["health", ..]) => {
                conn.respond(ApiError::not_found(format!(
                    "no route {} {}",
                    request.method, request.path
                )))
                .await;
            }
            _ => conn.respond(ApiError::not_found("not found")).await,
        }
    }

    /// A thread id from a path segment or header.
    pub(crate) fn thread_id(text: &str) -> Result<AgentId, ApiError> {
        text.trim()
            .parse()
            .map_err(|_| ApiError::not_found(format!("no session '{text}'")))
    }

    /// A new conversation, optionally starting from `history`, with
    /// `system` added to the system prompt.
    pub(crate) async fn new_thread(
        &self,
        history: Vec<StandardMessage>,
        system: Option<&str>,
        title: Option<String>,
    ) -> Result<AgentId, ApiError> {
        let config = self.config();
        let provider = config.llm_provider.clone();
        let handle = self
            .kernel
            .create_agent_full(AgentConfig {
                name: "api-agent".into(),
                task: "assistant behind the HTTP API".into(),
                llm_provider: provider.clone(),
                permission_profile: self
                    .settings
                    .permission_profile
                    .clone()
                    .unwrap_or_else(|| config.permission_profile.clone()),
                priority: Priority::default(),
                sandbox_config: Some(crate::session::workspace_sandbox(
                    self.kernel.sandbox_manager.default_agent_config(),
                    self.workspace.clone(),
                )),
            })
            .await
            .map_err(|error| ApiError::server(format!("failed to create the agent: {error}")))?;
        let thread = handle.id;
        if !history.is_empty() {
            // Written before the agent's first turn, which starts from the
            // newest stored conversation.
            let mut messages = vec![StandardMessage::system(self.kernel.default_system_prompt())];
            messages.extend(history);
            self.kernel
                .context_manager
                .save_conversation(&uuid::Uuid::new_v4().to_string(), thread, &messages)
                .map_err(|error| ApiError::server(error.to_string()))?;
        }
        self.hub
            .start_thread(
                Some(thread),
                Some(title.unwrap_or_else(|| "API session".into())),
            )
            .await?;
        if let Err(error) = self.kernel.adopt_workspace_project(thread) {
            tracing::debug!(%error, "project memory is off for this conversation");
        }
        AgentConnector::connect(&*self.kernel.connector, thread, &provider)
            .await
            .map_err(|error| {
                ApiError::new(
                    502,
                    "server_error",
                    format!("failed to connect to the model provider '{provider}': {error}"),
                )
            })?;
        if let Some(system) = system.map(str::trim).filter(|system| !system.is_empty()) {
            let prompt = format!("{}\n\n{system}", self.kernel.default_system_prompt());
            self.kernel
                .set_agent_system_prompt(thread, &prompt)
                .await
                .map_err(|error| ApiError::server(error.to_string()))?;
        }
        self.opened.lock().expect("opened").insert(thread);
        Ok(thread)
    }

    /// Make an existing thread ready for a turn in this process.
    pub(crate) async fn open_thread(&self, thread: AgentId) -> Result<(), ApiError> {
        if self.opened.lock().expect("opened").contains(&thread) {
            return Ok(());
        }
        self.hub
            .thread(thread)
            .await
            .map_err(|_| ApiError::not_found(format!("no session '{thread}'")))?;
        let provider = self
            .kernel
            .agent_manager
            .get_agent_provider(thread)
            .unwrap_or_else(|| self.config().llm_provider);
        AgentConnector::connect(&*self.kernel.connector, thread, &provider)
            .await
            .map_err(|error| {
                ApiError::new(
                    502,
                    "server_error",
                    format!("failed to connect to the model provider '{provider}': {error}"),
                )
            })?;
        self.opened.lock().expect("opened").insert(thread);
        Ok(())
    }

    pub(crate) fn forget_thread(&self, thread: AgentId) {
        self.opened.lock().expect("opened").remove(&thread);
        self.store.forget_thread(&thread.to_string());
    }

    /// Start a turn.
    pub(crate) async fn start_turn(&self, input: TurnInput) -> Result<RunningTurn, ApiError> {
        self.open_thread(input.thread).await?;
        let attachments = kernel::conversation::turn_images(&input.images)?;
        let turn_id = uuid::Uuid::new_v4().to_string();
        let frames = ConversationHost::open_turn(
            &self.hub,
            &ConversationCaller::system(),
            TurnOpen::Start {
                thread: input.thread,
                turn_id: turn_id.clone(),
                input: input.input,
                attachments,
                mode: input.mode,
                client: input.client,
                dry_run: false,
            },
        )
        .await?;
        Ok(RunningTurn {
            thread: input.thread,
            turn_id,
            frames,
            done: false,
        })
    }

    /// Run a turn to its end.
    pub(crate) async fn run_turn(&self, input: TurnInput) -> Result<(String, TurnLog), ApiError> {
        let mut turn = self.start_turn(input).await?;
        let mut log = TurnLog::default();
        while let Some(item) = turn.next().await {
            log.observe(&item);
        }
        Ok((turn.turn_id, log))
    }

    /// Messages in the thread's stored conversation.
    pub(crate) async fn messages(&self, thread: AgentId) -> Vec<StandardMessage> {
        let Ok(conversation) = self.kernel.agent_conversation_id(thread).await else {
            return Vec::new();
        };
        self.kernel
            .context_manager
            .load_conversation(&conversation)
            .unwrap_or_default()
    }

    /// The heartbeat interval of streams.
    pub(crate) fn heartbeat(&self) -> Duration {
        match self.settings.heartbeat_seconds {
            0 => Duration::from_secs(24 * 60 * 60),
            seconds => Duration::from_secs(seconds),
        }
    }

    /// Stop the turn of a stream whose client went away.
    pub(crate) async fn client_gone(&self, turn: &RunningTurn) {
        if self.settings.interrupt_on_disconnect {
            let _ = self.hub.interrupt_turn(turn.thread, &turn.turn_id).await;
        }
    }
}

/// Seconds since the epoch.
pub(crate) fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_and_parse() {
        let settings = ApiSettings::parse("llm_provider = \"x\"\n").unwrap();
        assert_eq!(settings.bind, DEFAULT_BIND);
        assert!(settings.session_reuse && !settings.enabled && !settings.honor_model);
        let settings = ApiSettings::parse(
            "[api_server]\nenabled = true\nbind = \"127.0.0.1:9000\"\ntool_progress = \"event\"\nmode = \"auto\"\ncors_origins = [\"*\"]\n",
        )
        .unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.bind, "127.0.0.1:9000");
        assert_eq!(settings.turn_mode().unwrap(), TurnMode::Auto);
        assert!(ApiSettings::parse("[api_server]\ntool_progress = \"loud\"\n").is_err());
        assert!(ApiSettings::parse("[api_server]\nmode = \"fast\"\n").is_err());
        assert!(ApiSettings::parse("[api_server]\nno_such_key = 1\n").is_err());
    }

    #[test]
    fn a_generated_key_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let settings = ApiSettings {
            key_env: "STARLINGS_API_KEY_UNSET_IN_TESTS".into(),
            ..ApiSettings::default()
        };
        let (first, generated) = resolve_key(&settings, dir.path()).unwrap();
        assert!(generated && first.starts_with("sk-starlings-"));
        let (second, generated) = resolve_key(&settings, dir.path()).unwrap();
        assert!(!generated);
        assert_eq!(first, second);
        let settings = ApiSettings {
            key: Some("configured".into()),
            ..settings
        };
        assert_eq!(resolve_key(&settings, dir.path()).unwrap().0, "configured");
    }

    #[cfg(unix)]
    #[test]
    fn a_generated_key_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("api_server");
        let settings = ApiSettings {
            key_env: "STARLINGS_API_KEY_UNSET_IN_TESTS".into(),
            ..ApiSettings::default()
        };
        resolve_key(&settings, &dir).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("key")), 0o600);
    }
}
