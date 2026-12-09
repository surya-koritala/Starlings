//! The chat backend of the desktop app and the web dashboard.
//!
//! Both windowed clients call one dispatcher, `App::call`, with a command
//! name and JSON arguments; the desktop through a Tauri command, the web
//! dashboard through `POST /api/call` (`web`). Turns, answers, steering and
//! interrupts go to the conversation hub over the wire protocol, on an
//! authenticated loopback syscall service, as the TUI's do. Slash commands
//! run through `Chat::run`, the code the
//! terminal chat uses, so every surface behaves the same. Setup runs
//! `starlings setup`'s own steps, and a model switch is `/model`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gateway::jobs::JobCommand;
use harness_server::ConversationHub;
use kernel::config::Config;
use kernel::connector::AgentConnector;
use kernel::syscall_server::SyscallServer;
use kernel::timers::Schedule;
use kernel::{AgentId, AgentKernelImpl};
use serde::Deserialize;
use serde_json::{json, Value};
use starlings_sdk::{
    ConnectionProfile, KernelClient, ServerRequestAnswer, ThreadStartOptions, TurnEvent, TurnImage,
    TurnItem, TurnMode, TurnOptions,
};
use tokio::sync::Mutex;

use crate::commands::{configured_model, new_conversation, recent_history, Chat, Effect};

/// Dashboard accounts and their sessions.
pub mod accounts;
/// The pages beside the chat.
mod docs;
mod pages;
/// The configuration file as the settings pages edit it.
pub mod settings;
mod sign_in;
mod tunnel;
/// The window side of the `desktop_ui` tools.
pub mod ui;
/// The HTTP server of the web dashboard.
pub mod web;

/// Which client the backend serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Desktop,
    Web,
}

impl Surface {
    fn name(self) -> &'static str {
        match self {
            Surface::Desktop => "desktop",
            Surface::Web => "web",
        }
    }
}

/// Where items of a running command go (turn items for `start_turn`).
pub type Events<'a> = &'a (dyn Fn(Value) + Send + Sync);

/// The authenticated loopback syscall service the backend's wire clients use.
#[derive(Clone)]
pub struct Wire {
    pub address: String,
    pub token: String,
}

/// The chat backend of one desktop app or web server process.
pub struct App {
    kernel: Arc<AgentKernelImpl>,
    hub: ConversationHub,
    surface: Surface,
    config_path: PathBuf,
    config: std::sync::Mutex<Config>,
    workspace: std::sync::Mutex<Option<PathBuf>>,
    wire: Wire,
    control: Mutex<KernelClient>,
    chats: Mutex<HashMap<AgentId, Arc<Mutex<Chat>>>>,
    ui: Arc<ui::UiBridge>,
}

fn arg<T: for<'de> Deserialize<'de>>(args: &Value, name: &str) -> Result<T, String> {
    serde_json::from_value(args.get(name).cloned().unwrap_or(Value::Null))
        .map_err(|error| format!("argument `{name}`: {error}"))
}

fn thread_arg(args: &Value) -> Result<AgentId, String> {
    arg::<String>(args, "thread")?
        .parse()
        .map_err(|_| "argument `thread` is not a conversation id".to_string())
}

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

impl App {
    /// Serve `kernel`'s syscalls on an ephemeral authenticated loopback port
    /// and connect the backend's control client to it.
    pub async fn start(
        kernel: Arc<AgentKernelImpl>,
        hub: ConversationHub,
        config: Config,
        config_path: PathBuf,
        surface: Surface,
    ) -> Result<Arc<Self>, String> {
        let token = format!("{}-{}", surface.name(), uuid::Uuid::new_v4().simple());
        let server = SyscallServer::bind(Arc::clone(&kernel), "127.0.0.1:0")
            .await
            .map_err(|error| format!("cannot bind the {} service: {error}", surface.name()))?
            .with_auth_token(token.clone());
        let address = server.local_addr().map_err(text)?.to_string();
        tokio::spawn(async move {
            if let Err(error) = server.serve().await {
                tracing::error!("chat backend service stopped: {error}");
            }
        });
        let wire = Wire { address, token };
        let control = Self::connect(&wire).await?;
        let ui = Arc::new(ui::UiBridge::default());
        kernel.attach_client_ui(ui.clone());
        let app = Arc::new(Self {
            kernel,
            hub,
            surface,
            config_path,
            config: std::sync::Mutex::new(config),
            workspace: std::sync::Mutex::new(None),
            wire,
            control: Mutex::new(control),
            chats: Mutex::new(HashMap::new()),
            ui,
        });
        app.ui.set_app(&app);
        Ok(app)
    }

    /// The folder new conversations work in (`desktop_project` open).
    fn workspace(&self) -> Option<PathBuf> {
        self.workspace.lock().expect("workspace lock").clone()
    }

    async fn connect(wire: &Wire) -> Result<KernelClient, String> {
        ConnectionProfile::plaintext(&wire.address)
            .connect(Some(&wire.token))
            .await
            .map_err(text)
    }

    /// The loopback service, for other wire clients of the same process.
    pub fn wire(&self) -> &Wire {
        &self.wire
    }

    fn config(&self) -> Config {
        self.config.lock().expect("config lock").clone()
    }

    /// Run one command. `events` receives the items of a turn as they come.
    pub async fn call(
        &self,
        command: &str,
        args: Value,
        events: Events<'_>,
    ) -> Result<Value, String> {
        match command {
            "bootstrap" => Ok(self.bootstrap()),
            "sessions" => self.sessions(args).await,
            "new_session" => self.new_session().await,
            "open_session" => self.open_session(thread_arg(&args)?).await,
            "start_turn" => self.start_turn(args, events).await,
            "answer" => {
                let answer: ServerRequestAnswer = arg(&args, "answer")?;
                let resolution = self
                    .control
                    .lock()
                    .await
                    .answer_server_request(
                        arg::<String>(&args, "thread")?,
                        arg::<String>(&args, "request_id")?,
                        answer,
                    )
                    .await
                    .map_err(text)?;
                Ok(json!(resolution))
            }
            "steer" => {
                let queued = self
                    .control
                    .lock()
                    .await
                    .turn_steer(
                        arg::<String>(&args, "thread")?,
                        arg::<String>(&args, "turn_id")?,
                        arg::<String>(&args, "text")?,
                    )
                    .await
                    .map_err(text)?;
                Ok(json!(queued))
            }
            "interrupt" => {
                let accepted = self
                    .control
                    .lock()
                    .await
                    .turn_interrupt(
                        arg::<String>(&args, "thread")?,
                        arg::<String>(&args, "turn_id")?,
                    )
                    .await
                    .map_err(text)?;
                Ok(json!(accepted))
            }
            "command" => self.command(args).await,
            "header" => self.header(thread_arg(&args)?).await,
            "memory" => {
                let entries = crate::memory_cmd::entries(&self.kernel, thread_arg(&args)?)?;
                Ok(json!(entries))
            }
            "memory_pin" | "memory_forget" => {
                let id: String = arg(&args, "id")?;
                if id.split_whitespace().count() != 1 {
                    return Err("argument `id` is one memory id".into());
                }
                let verb = if command == "memory_pin" {
                    "pin"
                } else {
                    "forget"
                };
                let line = format!("/memory {verb} {id}");
                Ok(json!(
                    crate::memory_cmd::run(&self.kernel, thread_arg(&args)?, &line).await
                ))
            }
            "skills" => {
                let skills = self
                    .hub
                    .thread_skills(thread_arg(&args)?)
                    .await
                    .map_err(|error| error.message)?;
                Ok(json!(skills))
            }
            "skill_set" => {
                let skill = self
                    .hub
                    .set_thread_skill(
                        thread_arg(&args)?,
                        arg::<String>(&args, "name")?,
                        arg::<Option<String>>(&args, "scope")?,
                        arg::<bool>(&args, "enabled")?,
                    )
                    .await
                    .map_err(|error| error.message)?;
                Ok(json!(skill))
            }
            "mcp" => Ok(json!(self.kernel.mcp().status().await)),
            "mcp_add" => self.mcp_add(args).await,
            "usage" => Ok(self.usage().await),
            "jobs" => self.jobs(),
            "job_pause" | "job_resume" | "job_remove" => {
                let id: String = arg(&args, "id")?;
                let command = match command {
                    "job_pause" => JobCommand::Pause { id },
                    "job_resume" => JobCommand::Resume { id },
                    _ => JobCommand::Remove { id },
                };
                Ok(json!(
                    gateway::jobs::apply(&self.kernel, command, None).await?
                ))
            }
            // The emergency stop; the token holder is the installation's
            // owner.
            "estop" | "estop_engage" | "estop_release" => {
                let data_dir = self
                    .config
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .data_dir
                    .clone();
                let by = format!("dashboard ({})", self.surface.name());
                let message = match command {
                    "estop_engage" => {
                        let reason: Option<String> = arg(&args, "reason")?;
                        crate::estop_cmd::switch(&data_dir, Some(&reason.unwrap_or_default()), &by)
                    }
                    "estop_release" => crate::estop_cmd::switch(&data_dir, None, &by),
                    _ => crate::estop_cmd::describe(kernel::estop::status_at(&data_dir).as_ref()),
                };
                Ok(json!({
                    "engaged": kernel::estop::status_at(&data_dir),
                    "message": message,
                }))
            }
            "docs" => Ok(docs::list()),
            "doc" => docs::read(&args),
            "docs_search" => docs::search(&args),
            "ssh_tunnel_start" | "ssh_tunnel_stop" | "ssh_tunnel"
                if self.surface != Surface::Desktop =>
            {
                Err("an SSH tunnel is opened by the desktop app".into())
            }
            "ssh_tunnel_start" => tunnel::start(&args).await,
            "ssh_tunnel_stop" => Ok(json!(tunnel::stop())),
            "ssh_tunnel" => Ok(tunnel::status()),
            "sign_ins" => self.sign_ins(&args),
            "sign_in" => self.sign_in(&args, events).await,
            "ui_answer" => {
                let id: String = arg(&args, "id")?;
                let answer = match arg::<Option<String>>(&args, "error")? {
                    Some(error) => Err(error),
                    None => Ok(args.get("result").cloned().unwrap_or(Value::Null)),
                };
                Ok(json!(self.ui.answer(&id, answer)))
            }
            "setup_catalog" => Ok(self.setup_catalog()),
            "setup_save" => self.setup_save(args).await,
            other => match self.page(other, &args).await {
                Some(result) => result,
                None => Err(format!("unknown command `{other}`")),
            },
        }
    }

    /// The scheduled jobs of this profile, as `starlings jobs list` has them.
    fn jobs(&self) -> Result<Value, String> {
        let jobs = self.kernel.context_manager.scheduled_jobs().map_err(text)?;
        Ok(json!({
            "available": true,
            "note": "Jobs run while `starlings gateway` is running. Add one with: starlings jobs add \"every day at 9am\" \"<prompt>\"",
            "jobs": jobs
                .iter()
                .map(|job| json!({
                    "id": job.id,
                    "name": job.prompt.chars().take(60).collect::<String>(),
                    "prompt": job.prompt,
                    "schedule": Schedule::from_spec(&job.spec)
                        .map_or_else(|_| job.schedule.clone(), |schedule| schedule.describe()),
                    "schedule_text": job.schedule,
                    "next_run": job.next_run_at,
                    "paused": job.paused,
                    "last_run": job.last_run_at,
                    "last_status": job.last_status,
                    "deliver": job.deliver,
                    "run_count": job.run_count,
                }))
                .collect::<Vec<_>>(),
        }))
    }

    fn bootstrap(&self) -> Value {
        let config = self.config();
        json!({
            "surface": self.surface.name(),
            "version": env!("CARGO_PKG_VERSION"),
            "setup_complete": config.setup_complete
                || crate::providers::provider_from_config(&config).is_some(),
            "provider": config.llm_provider,
            "model": configured_model(&config),
            "commands": crate::slash::catalog()
                .iter()
                .filter(|(usage, _)| !usage.starts_with("/quit"))
                .map(|(usage, description)| json!({"usage": usage, "description": description}))
                .collect::<Vec<_>>(),
            "image_types": kernel::vision::IMAGE_MEDIA_TYPES,
            "max_images": match kernel::vision::limits().max_images_per_turn {
                0 => 1000,
                most => most,
            },
            "max_image_bytes": kernel::vision::limits().source_cap(),
            "language": settings::language(&self.config_path),
            "profile": kernel::config::active_profile(),
        })
    }

    async fn sessions(&self, args: Value) -> Result<Value, String> {
        let current = arg::<Option<String>>(&args, "current")?
            .and_then(|thread| thread.parse().ok())
            .unwrap_or_else(AgentId::nil);
        let threads = self.hub.threads().await.map_err(|error| error.message)?;
        let archived = arg::<Option<bool>>(&args, "archived")?.unwrap_or(false);
        let meta = self.session_meta();
        let mut sessions: Vec<(bool, Value)> =
            crate::commands::sessions(&self.kernel, &threads, current)
                .into_iter()
                .filter_map(|session| {
                    let mark = meta
                        .get(&session.thread.to_string())
                        .cloned()
                        .unwrap_or_default();
                    if mark.archived != archived {
                        return None;
                    }
                    Some((
                        mark.pinned,
                        json!({
                            "thread": session.thread.to_string(),
                            "title": mark.title.unwrap_or(session.title),
                            "updated": session.updated,
                            "when": crate::commands::when(&session.updated),
                            "current": session.current,
                            "pinned": mark.pinned,
                            "archived": mark.archived,
                        }),
                    ))
                })
                .collect();
        // Pinned first; each group stays newest first.
        sessions.sort_by_key(|(pinned, _)| !pinned);
        Ok(json!(sessions
            .into_iter()
            .map(|(_, session)| session)
            .collect::<Vec<_>>()))
    }

    fn chat_for(&self, thread: AgentId) -> Chat {
        let config = self.config();
        let provider = self
            .kernel
            .agent_manager
            .get_agent_provider(thread)
            .unwrap_or_else(|| config.llm_provider.clone());
        let mut chat = Chat {
            kernel: Arc::clone(&self.kernel),
            hub: self.hub.clone(),
            model: configured_model(&config),
            session: crate::slash::Session::persistent(&config, self.config_path.clone()),
            config,
            thread,
            provider,
            orchestrated: false,
            dry_run: false,
            workspace: self.workspace(),
            voice: Default::default(),
        };
        chat.refresh_model();
        chat
    }

    async fn chat(&self, thread: AgentId) -> Arc<Mutex<Chat>> {
        let mut chats = self.chats.lock().await;
        Arc::clone(
            chats
                .entry(thread)
                .or_insert_with(|| Arc::new(Mutex::new(self.chat_for(thread)))),
        )
    }

    async fn new_session(&self) -> Result<Value, String> {
        let config = self.config();
        let thread = new_conversation(
            &self.kernel,
            &self.hub,
            &config,
            &config.llm_provider,
            self.workspace(),
        )
        .await?;
        self.chat(thread).await;
        Ok(json!({ "thread": thread.to_string(), "history": [] }))
    }

    async fn open_session(&self, thread: AgentId) -> Result<Value, String> {
        self.hub
            .start_thread(Some(thread), None)
            .await
            .map_err(|error| format!("could not open {thread}: {}", error.message))?;
        let provider = self.chat(thread).await.lock().await.provider.clone();
        AgentConnector::connect(&*self.kernel.connector, thread, &provider)
            .await
            .map_err(|error| format!("could not open {thread}: {error}"))?;
        let history = recent_history(&self.kernel, thread, 50).await;
        Ok(json!({ "thread": thread.to_string(), "history": history_json(history) }))
    }

    async fn start_turn(&self, args: Value, events: Events<'_>) -> Result<Value, String> {
        let thread = thread_arg(&args)?;
        let input: String = arg(&args, "input")?;
        let mode: TurnMode = arg::<Option<TurnMode>>(&args, "mode")?.unwrap_or_default();
        let mut images: Vec<TurnImage> =
            arg::<Option<Vec<TurnImage>>>(&args, "images")?.unwrap_or_default();
        // What `!command`s printed, `@references` and `/image` attachments
        // go with the message, as in the terminal.
        let input = {
            let chat = self.chat(thread).await;
            let chat = chat.lock().await;
            let (input, attached, _) = crate::slash::prepare(&chat, &input).await;
            images.extend(
                attached
                    .iter()
                    .map(|image| TurnImage::from_bytes(image.media_type.clone(), &image.bytes)),
            );
            input
        };
        let mut options = TurnOptions::interactive().with_mode(mode);
        if let Some(turn_id) = arg::<Option<String>>(&args, "turn_id")? {
            options = options.with_turn_id(turn_id);
        }
        if !images.is_empty() {
            // Refused here with the kernel's own reason rather than after a
            // round trip.
            kernel::conversation::turn_images(&images).map_err(|error| error.message)?;
            options = options.with_attachments(images);
        }
        {
            let chat = self.chat(thread).await;
            let mut chat = chat.lock().await;
            chat.orchestrated = mode == TurnMode::Orchestrate;
            if chat.dry_run && mode == TurnMode::Direct {
                options = options.with_dry_run(true);
            }
        }
        // A connection of its own: turns on other conversations, answers
        // and interrupts are never queued behind this one.
        let mut client = Self::connect(&self.wire).await?;
        client
            .thread_start(ThreadStartOptions {
                agent_id: Some(thread.to_string()),
                ..ThreadStartOptions::default()
            })
            .await
            .map_err(text)?;
        // The window running the turn is the one `desktop_ui` tools act on.
        let (_attached, mut actions) = self.ui.attach(thread);
        let outcome = {
            let turn = client.run_turn(thread.to_string(), input, options, |_, event| {
                let item = match event {
                    TurnEvent::Item(item) => serde_json::to_value(item),
                    TurnEvent::Request(request) => serde_json::to_value(TurnItem::ServerRequest {
                        request: request.clone(),
                    }),
                };
                if let Ok(item) = item {
                    events(item);
                }
            });
            tokio::pin!(turn);
            loop {
                tokio::select! {
                    outcome = &mut turn => break outcome.map_err(text)?,
                    Some(action) = actions.recv() => events(action),
                }
            }
        };
        let _ = client.close().await;
        Ok(json!({
            "stop_reason": outcome.stop_reason,
            "content": outcome.content,
            "usage": outcome.usage,
            "receipt_id": outcome.receipt_id,
            "header": self.header(thread).await?,
        }))
    }

    async fn command(&self, args: Value) -> Result<Value, String> {
        let thread = thread_arg(&args)?;
        let line: String = arg(&args, "line")?;
        let line = line.trim();
        let words: Vec<&str> = line.split_whitespace().collect();
        if matches!(words.first(), Some(&"/quit" | &"/exit" | &"/q")) {
            return Ok(outcome(
                thread,
                vec!["Close the window to leave.".into()],
                json!(null),
            ));
        }
        // Devices are granted only by a person at the terminal.
        if words.first() == Some(&"/peripheral")
            && matches!(words.get(1), Some(&"approve" | &"revoke"))
        {
            return Ok(outcome(
                thread,
                vec!["Granting and revoking devices is a terminal command: run `starlings` and use /peripheral there.".into()],
                json!(null),
            ));
        }
        let chat = self.chat(thread).await;
        let mut chat = chat.lock().await;
        if let Some(mode) = arg::<Option<TurnMode>>(&args, "mode")? {
            chat.orchestrated = mode == TurnMode::Orchestrate;
        }
        let Some(result) = chat.run(line).await else {
            return Err("not a command: commands start with /".into());
        };
        let now = chat.thread;
        let effect = match result.effect {
            Effect::None | Effect::Exit => json!(null),
            Effect::Client(effect) => effect.json(),
            Effect::Turn(input) => json!({"kind": "turn", "input": input}),
            Effect::Pick(_) => json!({"kind": "pick"}),
            Effect::Switched { history, new } => {
                json!({"kind": "switched", "new": new, "history": history_json(history)})
            }
        };
        drop(chat);
        if now != thread {
            let mut chats = self.chats.lock().await;
            if let Some(moved) = chats.remove(&thread) {
                // The old conversation keeps a state of its own.
                chats.insert(now, moved);
                chats.insert(thread, Arc::new(Mutex::new(self.chat_for(thread))));
            }
        }
        if matches!(words.first(), Some(&"/model")) && words.len() > 1 && line.contains("--save") {
            if let Ok(config) = Config::try_load_from(&self.config_path) {
                let mut config = config;
                crate::credentials::hydrate(&mut config);
                *self.config.lock().expect("config lock") = config;
            }
        }
        let mut result_json = outcome(now, result.lines, effect);
        // Text a command left for the input (an earlier prompt to edit).
        if let Some(draft) = self.chat(now).await.lock().await.session.take_draft() {
            result_json["draft"] = json!(draft);
        }
        Ok(result_json)
    }

    async fn header(&self, thread: AgentId) -> Result<Value, String> {
        let chat = self.chat(thread).await;
        let mut chat = chat.lock().await;
        chat.refresh_model();
        let (tokens, cost) = chat.usage();
        let context = self.kernel.context_usage(thread);
        Ok(json!({
            "thread": thread.to_string(),
            "provider": chat.provider,
            "model": chat.model,
            "tokens": tokens,
            "cost_usd": cost.map(|(usd, _)| usd),
            "cost_estimated": cost.is_some_and(|(_, estimated)| estimated),
            "cost_text": crate::commands::cost_text(cost).trim_start_matches(" · ").to_string(),
            "prompt_tokens": context.as_ref().map(|usage| usage.prompt_tokens).unwrap_or(0),
            "context_window": context.as_ref().and_then(|usage| usage.context_window),
            "dry_run": chat.dry_run,
        }))
    }

    async fn usage(&self) -> Value {
        let threads = self.hub.threads().await.unwrap_or_default();
        let mut by_model: std::collections::BTreeMap<String, kernel::context::ModelUsageTotal> =
            Default::default();
        let mut conversations = Vec::new();
        for session in crate::commands::sessions(&self.kernel, &threads, AgentId::nil()) {
            let rows = self
                .kernel
                .context_manager
                .agent_usage_by_model(session.thread);
            if rows.is_empty() {
                continue;
            }
            let tokens: u64 = rows.iter().map(|row| row.tokens).sum();
            let cost = crate::pricing::cost(&rows);
            conversations.push(json!({
                "thread": session.thread.to_string(),
                "title": session.title,
                "when": crate::commands::when(&session.updated),
                "tokens": tokens,
                "cost_usd": cost.map(|(usd, _)| usd),
                "cost_estimated": cost.is_some_and(|(_, estimated)| estimated),
            }));
            for row in rows {
                let key = format!("{}\u{0}{}", row.provider, row.model);
                let total =
                    by_model
                        .entry(key)
                        .or_insert_with(|| kernel::context::ModelUsageTotal {
                            provider: row.provider.clone(),
                            model: row.model.clone(),
                            ..Default::default()
                        });
                total.turns += row.turns;
                total.tokens += row.tokens;
                total.input_tokens += row.input_tokens;
                total.output_tokens += row.output_tokens;
                total.cached_tokens += row.cached_tokens;
                total.cost_usd += row.cost_usd;
            }
        }
        let totals: Vec<_> = by_model.into_values().collect();
        let models: Vec<Value> = totals
            .iter()
            .map(|row| {
                let cost = crate::pricing::cost(std::slice::from_ref(row));
                json!({
                    "provider": row.provider,
                    "model": row.model,
                    "turns": row.turns,
                    "tokens": row.tokens,
                    "input_tokens": row.input_tokens,
                    "cached_tokens": row.cached_tokens,
                    "output_tokens": row.output_tokens,
                    "cost_usd": cost.map(|(usd, _)| usd),
                    "cost_estimated": cost.is_some_and(|(_, estimated)| estimated),
                })
            })
            .collect();
        let cost = crate::pricing::cost(&totals);
        json!({
            "models": models,
            "conversations": conversations,
            "tokens": totals.iter().map(|row| row.tokens).sum::<u64>(),
            "cost_usd": cost.map(|(usd, _)| usd),
            "cost_estimated": cost.is_some_and(|(_, estimated)| estimated),
        })
    }

    async fn mcp_add(&self, args: Value) -> Result<Value, String> {
        use kernel::mcp::{McpServerConfig, McpTransport};
        let name: String = arg(&args, "name")?;
        let url = arg::<Option<String>>(&args, "url")?.filter(|url| !url.trim().is_empty());
        let command =
            arg::<Option<String>>(&args, "command")?.filter(|command| !command.trim().is_empty());
        let normalized = crate::mcp::server_name(&name)
            .filter(|normalized| *normalized == name)
            .ok_or_else(|| {
                format!(
                    "'{name}' is not a valid name: use 1-32 lower-case letters, digits, '-' or '_'"
                )
            })?;
        let mut server = McpServerConfig {
            name: normalized,
            ..Default::default()
        };
        let preset = arg::<Option<String>>(&args, "preset")?.filter(|preset| !preset.is_empty());
        match (url, command) {
            _ if preset.is_some() => {
                let preset = preset.unwrap_or_default();
                let found = kernel::mcp::presets::find(&preset)
                    .ok_or_else(|| format!("there is no preset '{preset}'"))?;
                let extra: Vec<String> = arg::<Option<String>>(&args, "arguments")?
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
                server = found.server(&server.name, &extra)?;
            }
            (Some(url), None) => {
                server.transport = McpTransport::Http;
                server.url = Some(url.trim().to_string());
                crate::mcp::allow_url(&mut server)?;
            }
            (None, Some(command)) => {
                let mut words = command.split_whitespace().map(str::to_string);
                server.transport = McpTransport::Stdio;
                server.command = words.next();
                server.args = words.collect();
            }
            _ => return Err("give a URL (remote server) or a command (local server)".into()),
        }
        server.validate()?;
        let mut file = crate::mcp::ConfigFile::open(&self.config_path)?;
        if file.server(&server.name).is_ok() {
            return Err(format!(
                "an MCP server called '{}' already exists",
                server.name
            ));
        }
        file.upsert(&server).and_then(|_| file.save())?;
        let config = Config::try_load_from(&self.config_path).map_err(text)?;
        self.kernel
            .configure_mcp(config.mcp.clone())
            .map_err(text)?;
        let statuses = self.kernel.connect_mcp_servers().await;
        self.config.lock().expect("config lock").mcp = config.mcp;
        let status = statuses
            .into_iter()
            .find(|status| status.name == server.name);
        Ok(json!({
            "added": server.name,
            "config_path": self.config_path.display().to_string(),
            "status": status,
        }))
    }

    fn setup_catalog(&self) -> Value {
        let config = self.config();
        json!({
            "provider": config.llm_provider,
            "model": configured_model(&config),
            "setup_complete": config.setup_complete,
            "config_path": self.config_path.display().to_string(),
            "providers": crate::providers::KNOWN_PROVIDERS
                .iter()
                .filter(|known| known.listed)
                .map(|known| json!({
                    "id": known.id,
                    "name": known.name,
                    "needs_key": !known.key_env.is_empty() && !known.key_optional,
                    "takes_key": !known.key_env.is_empty(),
                    "key_optional": known.key_optional,
                    "local_url": known.local_url,
                    "default_model": known.default_model,
                    "has_key": crate::providers::key_variable(known).is_some()
                        || crate::credentials::load(known.id).is_some(),
                }))
                .collect::<Vec<_>>(),
        })
    }

    /// `starlings setup --non-interactive` with the answers from the form;
    /// a key given there is stored where `starlings setup` stores keys.
    async fn setup_save(&self, args: Value) -> Result<Value, String> {
        let provider: String = arg(&args, "provider")?;
        let key =
            zeroize::Zeroizing::new(arg::<Option<String>>(&args, "api_key")?.unwrap_or_default());
        if key.contains('\n') || key.contains('\r') {
            return Err("the key is one line".into());
        }
        let options = crate::setup::SetupOptions {
            provider: Some(provider),
            model: arg::<Option<String>>(&args, "model")?.filter(|model| !model.trim().is_empty()),
            base_url: arg::<Option<String>>(&args, "base_url")?
                .filter(|url| !url.trim().is_empty()),
            api_key_stdin: !key.trim().is_empty(),
            non_interactive: true,
            skip_test: !arg::<Option<bool>>(&args, "test")?.unwrap_or(true),
            config_path: self.config_path.clone(),
            model_only: false,
        };
        let input = zeroize::Zeroizing::new(format!("{}\n", key.trim()));
        // The prompter borrows plain readers, so setup runs to completion on
        // a blocking thread of its own.
        let handle = tokio::runtime::Handle::current();
        let (result, transcript) = tokio::task::spawn_blocking(move || {
            let mut reader = std::io::Cursor::new(input.as_bytes().to_vec());
            let mut out = Vec::new();
            let result = {
                let mut io = crate::setup::Prompter::new(&mut reader, &mut out, false);
                handle.block_on(crate::setup::run(options, &mut io))
            };
            (result, String::from_utf8_lossy(&out).into_owned())
        })
        .await
        .map_err(text)?;
        let outcome =
            result.map_err(|error| format!("{error}\n{transcript}").trim().to_string())?;
        let mut config = Config::try_load_from(&self.config_path).map_err(text)?;
        crate::credentials::hydrate(&mut config);
        crate::providers::register_providers(&self.kernel, &config);
        crate::providers::register_auxiliary_model(&self.kernel, &config);
        *self.config.lock().expect("config lock") = config;
        self.chats.lock().await.clear();
        Ok(json!({
            "provider": outcome.provider,
            "model": outcome.model,
            "tested_ms": outcome.tested.map(|elapsed| elapsed.as_millis() as u64),
            "key_stored": outcome.stored_key.map(|location| location.to_string()),
            "transcript": transcript,
        }))
    }
}

fn history_json(history: Vec<(String, String)>) -> Value {
    json!(history
        .into_iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect::<Vec<_>>())
}

fn outcome(thread: AgentId, lines: Vec<String>, effect: Value) -> Value {
    json!({ "thread": thread.to_string(), "lines": lines, "effect": effect })
}
