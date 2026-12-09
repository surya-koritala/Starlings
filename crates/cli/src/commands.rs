//! Slash commands of the interactive clients (the full-screen chat and the
//! line REPL): one implementation, so both behave the same. A command is an
//! operator action on the conversation, run as the local operator through
//! the hub or the kernel; none is a tool the model can call.

use std::sync::Arc;

use harness_server::ConversationHub;
use kernel::config::Config;
use kernel::connector::AgentConnector;
use kernel::file_checkpoints::RewindOptions;
use kernel::{AgentConfig, AgentId, AgentKernelImpl, Priority};
use starlings_i18n::t;

use crate::rewind::{
    latest_turn_start, parse as parse_rewind, render_checkpoints, render_report, RewindCommand,
};

/// Every command, for `/help` and completion: usage and what it does.
pub const COMMANDS: &[(&str, &str)] = &[
    ("/help", "commands and keys"),
    (
        "/model [PROVIDER:]MODEL [--save]",
        "show the models, or switch this conversation (--save keeps it)",
    ),
    ("/retry", "take back the last exchange and ask it again"),
    ("/undo [--force]", "undo the last file change"),
    (
        "/rewind [ID] [--files|--conversation|--both]",
        "rewind files and/or the conversation",
    ),
    ("/checkpoints", "list file checkpoints"),
    (
        "/compress [FOCUS]",
        "summarise older messages now (also /compact)",
    ),
    ("/clear", "start a new conversation (also /new)"),
    (
        "/resume [N|ID]",
        "list saved conversations, or switch to one",
    ),
    ("/continue", "continue an interrupted orchestrated run"),
    (
        "/skills",
        "skills for this conversation; /skill enable|disable NAME",
    ),
    (
        "/skills search|browse|install|audit|update ...",
        "the skills hub; browse picks from it (also /NAME runs an enabled skill)",
    ),
    (
        "/learn [WHAT]",
        "write a skill from this chat, a directory or a URL",
    ),
    (
        "/plugins [list|enable NAME|disable NAME]",
        "installed plugins and their commands, to pick from",
    ),
    (
        "/personality [NAME|none]",
        "how the agent speaks (SOUL.md and named personalities)",
    ),
    ("/journey [graph]", "what Starlings has learned over time"),
    (
        crate::memory_cmd::MEMORY_USAGE,
        "what Starlings remembers about you and this project",
    ),
    ("/hooks", "the configured hooks (see `starlings hooks`)"),
    (
        crate::mcp_chat::MCP_USAGE,
        "MCP servers and their tools; enable, disable, restart, reload",
    ),
    (
        "/cost",
        "tokens and cost of this conversation (also /usage)",
    ),
    (
        "/moa [PRESET] PROMPT",
        "several models answer, then one writes the answer (/moa list)",
    ),
    ("/status", "model, context, workspace and settings"),
    (
        "/dry-run [on|off]",
        "judge changing tool calls instead of running them",
    ),
    ("/receipt [ID]", "the signed receipt of the latest turn"),
    ("/id", "the conversation id (resume with --conversation)"),
    ("/desktop stop|resume", "desktop control kill switch"),
    (
        "/peripheral [list|approve ID|revoke ID]",
        "camera, microphone and device grants",
    ),
    ("/quit", "exit (also /exit, Ctrl+D)"),
];

/// Whether command `name` changes the conversation or its history, so it
/// cannot run while a turn does.
pub fn needs_idle(name: &str) -> bool {
    matches!(
        name,
        "/model"
            | "/retry"
            | "/undo"
            | "/rewind"
            | "/compress"
            | "/compact"
            | "/clear"
            | "/new"
            | "/resume"
            | "/sessions"
            | "/history"
            | "/switch"
            | "/continue"
            | "/moa"
    ) || crate::slash::needs_idle(name)
}

/// The conversation the commands act on.
pub struct Chat {
    pub kernel: Arc<AgentKernelImpl>,
    pub hub: ConversationHub,
    pub config: Config,
    pub thread: AgentId,
    /// The provider the conversation's agent runs on.
    pub provider: String,
    /// The model to show; the provider's own id once a turn reported it.
    pub model: String,
    pub orchestrated: bool,
    pub dry_run: bool,
    pub workspace: Option<std::path::PathBuf>,
    /// Voice mode (`/voice`).
    pub voice: Arc<crate::voice_cmd::VoiceMode>,
    /// What the commands keep between lines: settings, the queue, a goal.
    pub session: crate::slash::Session,
}

/// A saved conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub thread: AgentId,
    pub title: String,
    pub updated: String,
    pub current: bool,
}

/// What a command asks the client to do besides showing its lines.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    None,
    Exit,
    /// Run this as a turn (`/retry`, `/continue`).
    Turn(String),
    /// Offer these conversations to pick from.
    Pick(Vec<Session>),
    /// The client is now on another conversation: show its recent messages.
    Switched {
        history: Vec<(String, String)>,
        new: bool,
    },
    /// Something only the client can do (open an editor, copy, repaint).
    Client(crate::slash::ClientEffect),
}

/// Lines to show and what follows.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub lines: Vec<String>,
    pub effect: Effect,
}

impl Outcome {
    fn lines(lines: Vec<String>) -> Self {
        Self {
            lines,
            effect: Effect::None,
        }
    }

    fn text(text: impl Into<String>) -> Self {
        Self::lines(text.into().lines().map(str::to_string).collect())
    }
}

/// The model `config` asks for.
pub fn configured_model(config: &Config) -> String {
    if config.llm_provider == "azure-openai" {
        config
            .azure_deployment
            .clone()
            .or_else(|| std::env::var("AZURE_OPENAI_DEPLOYMENT").ok())
            .unwrap_or_else(|| "gpt-4o".into())
    } else {
        config.default_model.clone()
    }
}

/// A new conversation in `workspace` on `provider`: a fresh agent with the
/// kernel's sandbox defaults and its thread, connected to the provider.
pub async fn new_conversation(
    kernel: &AgentKernelImpl,
    hub: &ConversationHub,
    config: &Config,
    provider: &str,
    workspace: Option<std::path::PathBuf>,
) -> Result<AgentId, String> {
    let handle = kernel
        .create_agent_full(AgentConfig {
            name: "cli-agent".into(),
            task: "interactive assistant".into(),
            llm_provider: provider.to_string(),
            permission_profile: config.permission_profile.clone(),
            priority: Priority::default(),
            sandbox_config: Some(crate::session::workspace_sandbox(
                kernel.sandbox_manager.default_agent_config(),
                workspace,
            )),
        })
        .await
        .map_err(|error| t!("failed to create agent: {error}", error = error))?;
    hub.start_thread(Some(handle.id), Some("cli-agent".into()))
        .await
        .map_err(|error| t!("failed to start the conversation: {error}", error = error))?;
    // Conversations started in the same repository share project memory.
    if let Err(error) = kernel.adopt_workspace_project(handle.id) {
        tracing::warn!(%error, "project memory is off for this conversation");
    }
    AgentConnector::connect(&*kernel.connector, handle.id, &provider.to_string())
        .await
        .map_err(|error| {
            t!(
                "failed to connect to LLM provider '{provider}': {error}",
                provider = provider,
                error = error
            )
        })?;
    Ok(handle.id)
}

/// Saved conversations, newest first, titled by their first message.
pub fn sessions(
    kernel: &AgentKernelImpl,
    threads: &[kernel::conversation::ThreadInfo],
    current: AgentId,
) -> Vec<Session> {
    // Newest first: the first conversation seen per agent gives the time,
    // the last (its oldest, which a rewind or retry forked from) the title.
    let mut latest: std::collections::HashMap<String, (String, String)> = Default::default();
    for (conversation, agent, updated) in kernel.context_manager.list_conversations() {
        latest
            .entry(agent)
            .and_modify(|(oldest, _)| *oldest = conversation.clone())
            .or_insert((conversation, updated));
    }
    let mut found: Vec<(Session, String)> = threads
        .iter()
        .filter_map(|thread| {
            let agent: AgentId = thread.agent_id.parse().ok()?;
            let current = agent == current;
            let (conversation, updated) = match latest.get(&thread.agent_id) {
                Some(found) => found.clone(),
                None if current => (String::new(), thread.created_at.clone()),
                None => return None,
            };
            let session = Session {
                thread: agent,
                title: String::new(),
                updated,
                current,
            };
            Some((session, conversation))
        })
        .collect();
    found.sort_by(|left, right| right.0.updated.cmp(&left.0.updated));
    found.truncate(50);
    found
        .into_iter()
        .map(|(mut session, conversation)| {
            if let Some(title) = crate::sessions_cmd::title_of(kernel, session.thread) {
                session.title = title;
                return session;
            }
            session.title = kernel
                .context_manager
                .load_conversation(&conversation)
                .ok()
                .and_then(|messages| {
                    messages
                        .into_iter()
                        .find(|message| message.role == "user")
                        .map(|message| {
                            message
                                .content
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                })
                .unwrap_or_else(|| t!("(no messages yet)").into());
            if let Some(title) = crate::slash::title_of(kernel, session.thread) {
                session.title = title;
            }
            session
        })
        .collect()
}

/// "today 14:03", "yesterday 09:12" or "2026-11-30" for an RFC 3339 time.
pub fn when(rfc3339: &str) -> String {
    let Ok(time) = chrono::DateTime::parse_from_rfc3339(rfc3339) else {
        return rfc3339.to_string();
    };
    let local = crate::sessions_cmd::in_zone(time);
    let today = crate::sessions_cmd::in_zone(chrono::Utc::now()).date_naive();
    match (today - local.date_naive()).num_days() {
        0 => t!("today {time}", time = local.format("%H:%M")),
        1 => t!("yesterday {time}", time = local.format("%H:%M")),
        _ => local.format("%Y-%m-%d").to_string(),
    }
}

/// The user and assistant text of the last `limit` messages of `thread`.
pub async fn recent_history(
    kernel: &AgentKernelImpl,
    thread: AgentId,
    limit: usize,
) -> Vec<(String, String)> {
    let Ok(conversation) = kernel.agent_conversation_id(thread).await else {
        return Vec::new();
    };
    let messages = kernel
        .context_manager
        .load_conversation(&conversation)
        .unwrap_or_default();
    let mut history: Vec<(String, String)> = messages
        .into_iter()
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .filter(|message| !message.content.trim().is_empty())
        .map(|message| (message.role, message.content))
        .collect();
    let skip = history.len().saturating_sub(limit);
    history.drain(..skip);
    history
}

impl Chat {
    /// The conversation's usage and cost.
    pub fn usage(&self) -> (u64, Option<(f64, bool)>) {
        let rows = self
            .kernel
            .context_manager
            .agent_usage_by_model(self.thread);
        (
            rows.iter().map(|row| row.tokens).sum(),
            crate::pricing::cost(&rows),
        )
    }

    /// The model to show: the configured one, else the one the provider
    /// reported for the latest turn.
    pub fn refresh_model(&mut self) {
        let configured = configured_model(&self.config);
        if !configured.is_empty() {
            self.model = configured;
        } else if let Some(record) = self.kernel.context_manager.latest_usage(self.thread) {
            if !record.model.is_empty() {
                self.model = record.model;
            }
        }
    }

    /// The provider-reported prompt of the latest request and the model's
    /// window (0 when unknown). The compaction budget is not used here: it
    /// counts a conservative estimate, not the provider's tokens.
    pub fn context(&self) -> Option<(u32, u32)> {
        let usage = self.kernel.context_usage(self.thread)?;
        (usage.prompt_tokens > 0).then(|| (usage.prompt_tokens, usage.context_window.unwrap_or(0)))
    }

    /// Run one command line. `None` when `line` is not a command.
    pub async fn run(&mut self, line: &str) -> Option<Outcome> {
        // The commands of `slash` (and `!command`) come first.
        if let Some(outcome) = Box::pin(crate::slash::run(self, line)).await {
            return Some(outcome);
        }
        let mut words = line.split_whitespace();
        let name = words.next()?;
        if !name.starts_with('/') {
            return None;
        }
        let rest: Vec<&str> = words.collect();
        let argument = line.trim()[name.len()..].trim();
        Some(match name {
            "/quit" | "/exit" | "/q" => Outcome {
                lines: Vec::new(),
                effect: Effect::Exit,
            },
            "/help" | "/?" => {
                let skills: Vec<String> = self
                    .hub
                    .thread_skills(self.thread)
                    .await
                    .map(|skills| {
                        skills
                            .into_iter()
                            .filter(|skill| skill.enabled)
                            .map(|skill| skill.name)
                            .collect()
                    })
                    .unwrap_or_default();
                let mut lines: Vec<String> = COMMANDS
                    .iter()
                    .map(|(usage, description)| {
                        format!(
                            "{}{}",
                            starlings_tui::chat::column(usage, 30),
                            starlings_i18n::tr(description)
                        )
                    })
                    .collect();
                lines.extend(crate::extensions::help_lines(&skills));
                Outcome::lines(lines)
            }
            "/id" => Outcome::text(self.thread.to_string()),
            "/status" => self.status(),
            "/cost" | "/usage" => self.cost(),
            "/model" => self.model(line).await,
            "/retry" => self.retry().await,
            "/undo" | "/rewind" | "/checkpoints" => self.rewind(line).await,
            "/compress" | "/compact" => {
                let focus = (!argument.is_empty()).then(|| argument.to_string());
                Outcome::text(crate::session::run_compact(&self.hub, self.thread, focus).await)
            }
            "/clear" | "/new" => self.clear().await,
            "/resume" | "/sessions" | "/history" | "/switch" => self.resume(argument).await,
            "/continue" if self.orchestrated => Outcome {
                lines: Vec::new(),
                effect: Effect::Turn(String::new()),
            },
            "/continue" => Outcome::text(t!(
                "Only an orchestrated run (--orchestrate) can be continued."
            )),
            "/skills" if rest.first() == Some(&"browse") && rest.len() <= 2 => {
                let data_dir = self.config.data_dir.clone();
                match crate::skill_hub::chat_picker(&self.kernel, &data_dir, rest.get(1).copied())
                    .await
                {
                    Ok(items) => Outcome {
                        lines: Vec::new(),
                        effect: Effect::Client(crate::slash::ClientEffect::Choose {
                            title: t!("Skills hub (Enter installs; ✓ installed, Enter audits)")
                                .to_string(),
                            items,
                        }),
                    },
                    Err(shown) => Outcome::text(shown),
                }
            }
            "/skills" if !rest.is_empty() => {
                let data_dir = self.config.data_dir.clone();
                match crate::skill_hub::chat_command(&self.kernel, &data_dir, &rest).await {
                    Some(text) => Outcome::text(text),
                    None => Outcome::text(crate::skill_hub::HUB_USAGE),
                }
            }
            "/plugins" | "/personality" | "/journey" | "/learn" => {
                crate::extensions::slash(self, name, argument).await
            }
            "/skills" => match self.hub.thread_skills(self.thread).await {
                Ok(skills) if skills.is_empty() => {
                    Outcome::text(t!("No skills apply to this conversation."))
                }
                Ok(skills) => Outcome::lines(skills.iter().map(skill_line).collect()),
                Err(error) => {
                    Outcome::text(t!("Skills unavailable: {error}", error = error.message))
                }
            },
            "/skill" => match rest.as_slice() {
                [action @ ("enable" | "disable"), name, scope @ ..] if scope.len() <= 1 => {
                    match self
                        .hub
                        .set_thread_skill(
                            self.thread,
                            *name,
                            scope.first().map(|scope| scope.to_string()),
                            *action == "enable",
                        )
                        .await
                    {
                        Ok(skill) => Outcome::text(skill_line(&skill)),
                        Err(error) => Outcome::text(t!("Refused: {error}", error = error.message)),
                    }
                }
                _ => Outcome::text(t!("Use: /skill enable|disable NAME [SCOPE]")),
            },
            "/memory" => {
                Outcome::text(crate::memory_cmd::run(&self.kernel, self.thread, line).await)
            }
            "/hooks" => Outcome::lines(crate::hooks_cmd::list_lines(&self.config)),
            "/mcp" => Outcome::lines(
                crate::mcp_chat::run(&self.kernel, &kernel::config::config_file_path(), &rest)
                    .await,
            ),
            "/moa" => match crate::moa::parse(&self.config, argument) {
                crate::moa::Request::List => Outcome::lines(crate::moa::list_lines(&self.config)),
                crate::moa::Request::Run { preset, prompt } => {
                    let gathered =
                        crate::moa::run_in_conversation(&self.config, preset.as_deref(), &prompt)
                            .await;
                    Outcome {
                        lines: gathered.lines,
                        effect: gathered.turn.map_or(Effect::None, Effect::Turn),
                    }
                }
            },
            "/dry-run" => {
                self.dry_run = match rest.as_slice() {
                    [] => !self.dry_run,
                    ["on"] => true,
                    ["off"] => false,
                    _ => return Some(Outcome::text(t!("Use: /dry-run [on|off]"))),
                };
                self.kernel.set_dry_run(self.thread, self.dry_run);
                Outcome::text(if self.dry_run {
                    t!("Dry run on: changing tool calls are judged, not executed.")
                } else {
                    t!("Dry run off.")
                })
            }
            "/receipt" => Outcome::text(crate::session::receipt_report(
                &self.kernel,
                self.thread,
                rest.first().copied(),
            )),
            "/desktop" => Outcome::text(match rest.first() {
                Some(&"stop") => {
                    self.kernel
                        .desktop_stop("operator command /desktop stop")
                        .await;
                    t!("Desktop control stopped. /desktop resume re-enables it.").to_string()
                }
                Some(&"resume") => {
                    self.kernel.desktop_resume();
                    t!("Desktop control resumed.").to_string()
                }
                _ => {
                    let state = match self.kernel.desktop().availability() {
                        Ok(()) => t!("available").to_string(),
                        Err(reason) => reason,
                    };
                    format!("{state}\n{}", t!("Use: /desktop stop | /desktop resume"))
                }
            }),
            "/peripheral" => Outcome::text(
                crate::peripheral::run(&self.kernel, line, on_terminal()).unwrap_or_default(),
            ),
            _ => match crate::extensions::dynamic(self, name, argument).await {
                Some(outcome) => outcome,
                None => Outcome::text(t!("Unknown command {name}. /help lists them.", name = name)),
            },
        })
    }

    fn status(&mut self) -> Outcome {
        self.refresh_model();
        let (tokens, cost) = self.usage();
        let mut lines = vec![
            format!(
                "  {}",
                t!(
                    "model         {model} (provider {provider})",
                    model = self.model,
                    provider = self.provider
                )
            ),
            format!("  {}", t!("conversation  {id}", id = self.thread)),
        ];
        if let Some(workspace) = &self.workspace {
            lines.push(format!(
                "  {}",
                t!("workspace     {path}", path = workspace.display())
            ));
        }
        lines.push(format!(
            "  {}",
            t!(
                "mode          {mode}{dry_run}",
                mode = if self.orchestrated {
                    t!("orchestrated (plan first; changes wait for approval)")
                } else {
                    t!("direct")
                },
                dry_run = if self.dry_run { t!(", dry run") } else { "" }
            )
        ));
        lines.push(match self.kernel.context_usage(self.thread) {
            Some(usage) if usage.prompt_tokens > 0 => format!(
                "  {}",
                t!(
                    "context       {tokens} prompt tokens{window}{budget}",
                    tokens = usage.prompt_tokens,
                    window = usage
                        .context_window
                        .map(|window| t!(" of a {window}-token window", window = window))
                        .unwrap_or_default(),
                    budget = if usage.budget_tokens > 0 {
                        t!(
                            "; older messages are paged out past an estimated {tokens}",
                            tokens = usage.budget_tokens
                        )
                    } else {
                        String::new()
                    }
                )
            ),
            _ => format!("  {}", t!("context       no request yet in this session")),
        });
        lines.push(format!(
            "  {}",
            t!(
                "usage         {tokens} tokens{cost}",
                tokens = tokens,
                cost = cost_text(cost)
            )
        ));
        Outcome::lines(lines)
    }

    pub(crate) fn cost(&self) -> Outcome {
        let rows = self
            .kernel
            .context_manager
            .agent_usage_by_model(self.thread);
        if rows.is_empty() {
            return Outcome::text(t!("No usage in this conversation yet."));
        }
        let mut lines = Vec::new();
        for row in &rows {
            lines.push(format!(
                "  {}",
                t!(
                    "{model} {turns} turn(s)  {input} in ({cached} cached)  {output} out{cost}",
                    model = format!(
                        "{:<28}",
                        if row.model.is_empty() {
                            row.provider.as_str()
                        } else {
                            row.model.as_str()
                        }
                    ),
                    turns = format!("{:>4}", row.turns),
                    input = format!("{:>9}", row.input_tokens),
                    cached = row.cached_tokens,
                    output = format!("{:>8}", row.output_tokens),
                    cost = cost_text(crate::pricing::cost(std::slice::from_ref(row)))
                )
            ));
        }
        let (tokens, cost) = self.usage();
        lines.push(format!(
            "  {}",
            t!(
                "total {tokens} tokens{cost}",
                tokens = tokens,
                cost = cost_text(cost)
            )
        ));
        if cost.is_some_and(|(_, estimated)| estimated) {
            lines.push(format!(
                "  {}",
                t!("≈ is an estimate from list prices; configure [budgets] pricing for exact charges")
            ));
        }
        let cache = self.kernel.prompt_cache_totals();
        if cache.input_tokens > 0 {
            lines.push(format!(
                "  {}",
                t!(
                    "prompt cache this session: {read} read, {written} written of {input} input tokens ({percent}% read)",
                    read = cache.cache_read_tokens,
                    written = cache.cache_write_tokens,
                    input = cache.input_tokens,
                    percent = format!("{:.0}", cache.hit_ratio() * 100.0)
                )
            ));
        }
        Outcome::lines(lines)
    }

    /// `/model`: the session's model switch (`model_switch`), shared with
    /// `starlings model`'s `--save`.
    async fn model(&mut self, line: &str) -> Outcome {
        let command = match crate::model_switch::parse(line) {
            Some(Ok(command)) => command,
            Some(Err(usage)) => return Outcome::text(usage),
            None => return Outcome::text(crate::model_switch::USAGE),
        };
        let text = crate::model_switch::run(
            &self.kernel,
            self.thread,
            &mut self.config,
            command,
            &kernel::config::config_file_path(),
        )
        .await;
        self.provider = self.config.llm_provider.clone();
        self.model = configured_model(&self.config);
        Outcome::text(text)
    }

    async fn retry(&mut self) -> Outcome {
        let conversation = match self.kernel.agent_conversation_id(self.thread).await {
            Ok(conversation) => conversation,
            Err(error) => return Outcome::text(t!("Retry failed: {error}", error = error)),
        };
        match self
            .kernel
            .rewind_last_exchange(self.thread, &conversation)
            .await
        {
            Ok((_, input)) => Outcome {
                lines: vec![t!("Took back the last exchange; asking again.").into()],
                effect: Effect::Turn(input),
            },
            Err(kernel::file_checkpoints::CheckpointError::NotFound) => {
                Outcome::text(t!("Nothing to retry yet."))
            }
            Err(error) => Outcome::text(t!("Retry failed: {error}", error = error)),
        }
    }

    async fn rewind(&mut self, line: &str) -> Outcome {
        let command = match parse_rewind(line) {
            Ok(Some(command)) => command,
            Ok(None) => return Outcome::text(t!("Unknown command.")),
            Err(usage) => return Outcome::text(usage),
        };
        let conversation = match self.kernel.agent_conversation_id(self.thread).await {
            Ok(conversation) => conversation,
            Err(error) => return Outcome::text(t!("Rewind failed: {error}", error = error)),
        };
        let checkpoints = self
            .kernel
            .list_checkpoints(self.thread, Some(&conversation));
        let options = |force| RewindOptions {
            force,
            preview: false,
        };
        let result = match command {
            RewindCommand::List => return Outcome::text(render_checkpoints(&checkpoints)),
            RewindCommand::Undo { force } => {
                self.kernel
                    .undo_last_step(self.thread, Some(&conversation), options(force))
                    .await
            }
            RewindCommand::Rewind { to, scope, force } => {
                let Some(to) = to.or_else(|| latest_turn_start(&checkpoints)) else {
                    return Outcome::text(t!("No checkpoints in this conversation."));
                };
                self.kernel
                    .rewind(self.thread, &conversation, to, scope, options(force))
                    .await
            }
        };
        Outcome::text(match result {
            Ok(report) => render_report(&report),
            Err(error) => t!("Rewind failed: {error}", error = error),
        })
    }

    async fn clear(&mut self) -> Outcome {
        match new_conversation(
            &self.kernel,
            &self.hub,
            &self.config,
            &self.provider,
            self.workspace.clone(),
        )
        .await
        {
            Ok(thread) => {
                self.kernel.set_dry_run(thread, self.dry_run);
                let previous = std::mem::replace(&mut self.thread, thread);
                self.kernel
                    .emit_hook(
                        previous,
                        kernel::hooks::HookEvent::SessionReset,
                        || serde_json::json!({ "new_thread_id": thread.to_string() }),
                    )
                    .await;
                crate::slash::entered(self).await;
                Outcome {
                    lines: vec![t!("New conversation {thread}.", thread = thread)],
                    effect: Effect::Switched {
                        history: Vec::new(),
                        new: true,
                    },
                }
            }
            Err(error) => Outcome::text(error),
        }
    }

    /// The saved conversations.
    pub async fn sessions(&self) -> Vec<Session> {
        let threads = self.hub.threads().await.unwrap_or_default();
        sessions(&self.kernel, &threads, self.thread)
    }

    async fn resume(&mut self, argument: &str) -> Outcome {
        let sessions = self.sessions().await;
        if argument.is_empty() {
            return Outcome {
                lines: Vec::new(),
                effect: Effect::Pick(sessions),
            };
        }
        let chosen = argument
            .parse::<usize>()
            .ok()
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| sessions.get(index).map(|session| session.thread))
            .or_else(|| {
                let matching: Vec<AgentId> = sessions
                    .iter()
                    .filter(|session| session.thread.to_string().starts_with(argument))
                    .map(|session| session.thread)
                    .collect();
                (matching.len() == 1).then(|| matching[0])
            })
            .or_else(|| argument.parse::<AgentId>().ok());
        match chosen {
            Some(thread) => self.switch_to(thread).await,
            None => Outcome::text(t!(
                "No conversation matches {argument}; /resume lists them.",
                argument = argument
            )),
        }
    }

    /// Continue `thread` from here.
    pub async fn switch_to(&mut self, thread: AgentId) -> Outcome {
        if thread == self.thread {
            return Outcome::text(t!("Already in that conversation."));
        }
        if let Err(error) = self.hub.start_thread(Some(thread), None).await {
            return Outcome::text(t!(
                "Could not resume {thread}: {error}",
                thread = thread,
                error = error.message
            ));
        }
        let provider = self
            .kernel
            .agent_manager
            .get_agent_provider(thread)
            .unwrap_or_else(|| self.provider.clone());
        if let Err(error) =
            AgentConnector::connect(&*self.kernel.connector, thread, &provider).await
        {
            return Outcome::text(t!(
                "Could not resume {thread}: {error}",
                thread = thread,
                error = error
            ));
        }
        self.thread = thread;
        self.provider = provider;
        self.kernel.set_dry_run(thread, self.dry_run);
        crate::slash::entered(self).await;
        self.refresh_model();
        let history = recent_history(&self.kernel, thread, 12).await;
        Outcome {
            lines: vec![t!("Resumed {thread}.", thread = thread)],
            effect: Effect::Switched {
                history,
                new: false,
            },
        }
    }
}

/// Whether standard input is a terminal: only a person at one may grant a
/// peripheral (`/peripheral approve`).
fn on_terminal() -> bool {
    // SAFETY: isatty only reads the descriptor's state.
    unsafe { libc::isatty(0) != 0 }
}

fn skill_line(skill: &kernel::conversation::ThreadSkill) -> String {
    use kernel::skills::SkillSource;
    format!(
        "  {} {} [{}] {}{}{} — {}",
        skill.name,
        skill.version,
        skill.scope,
        if skill.enabled {
            t!("enabled")
        } else {
            t!("disabled")
        },
        if skill.enabled && !skill.visible {
            t!(" (shadowed)")
        } else {
            ""
        },
        match skill.source {
            SkillSource::Installed => "",
            SkillSource::AgentAuthored => t!(" · agent-written"),
            SkillSource::Bundled => t!(" · starter"),
            SkillSource::Imported => t!(" · imported"),
        },
        skill.description
    )
}

/// " · $0.0012" / " · ≈$0.0012" / "" for an unknown cost.
pub fn cost_text(cost: Option<(f64, bool)>) -> String {
    match cost {
        Some((usd, estimated)) => format!(
            " · {}{}",
            if estimated { "≈" } else { "" },
            starlings_tui::chat::dollars(usd)
        ),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_in_the_help_is_handled() {
        // Each usage's command name reaches an arm of `Chat::run` (the
        // source is checked so the table and the dispatcher cannot drift).
        let source = include_str!("commands.rs");
        let body = &source[source.find("Some(match name {").unwrap()..];
        for (usage, _) in COMMANDS {
            let name = usage.split_whitespace().next().unwrap();
            assert!(
                body.contains(&format!("\"{name}\"")),
                "{name} is not handled"
            );
        }
    }

    #[test]
    fn removed_commands_stay_unknown() {
        // `/plan` and `/unlearn` once printed success without doing anything.
        // (`/learn` is back as a real turn: see `skill_hub::learn_prompt`.)
        let source = include_str!("commands.rs");
        let start = source.find("Some(match name {").unwrap();
        let body = &source[start..start + source[start..].find("fn status(").unwrap()];
        for removed in ["/plan", "/unlearn"] {
            assert!(!body.contains(&format!("\"{removed}\"")), "{removed}");
            assert!(!COMMANDS.iter().any(|(usage, _)| usage.starts_with(removed)));
        }
    }

    #[test]
    fn times_read_as_today_yesterday_or_a_date() {
        let now = chrono::Local::now();
        assert!(when(&now.to_rfc3339()).starts_with("today "));
        assert!(when(&(now - chrono::Duration::days(1)).to_rfc3339()).starts_with("yesterday "));
        assert_eq!(when("2020-01-02T03:04:05Z").len(), "2020-01-02".len());
        assert_eq!(when("not a time"), "not a time");
    }
}
