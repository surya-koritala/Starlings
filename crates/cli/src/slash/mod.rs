//! The rest of the slash commands, `!command` and what they keep between
//! lines: the work queue, a standing goal, a loop, background sessions,
//! attachments and the `[chat]` settings.
//!
//! [`run`](crate::slash::run) gets every line before the commands of [`crate::commands`] and
//! takes the ones it knows. Like those, each command is an action of the
//! local operator; none is a tool a model can call. What only a client can
//! do (open an editor, repaint, copy to the clipboard, open a picker) comes
//! back as a [`ClientEffect`](crate::slash::ClientEffect).

pub mod ext;
pub mod host;
pub mod refs;
pub mod settings;
pub mod work;

mod control;
pub mod display;
pub use display::PETS;
mod fronts;
mod info;
pub mod overlays;

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use kernel::config::Config;
use kernel::AgentId;
use starlings_tui::chat::{Choice, Display, StyledLine, Theme};

use crate::commands::{Chat, Effect, Outcome};
use settings::ChatSettings;

/// The commands of this module, for `/help` and completion: usage and what
/// it does.
pub const COMMANDS: &[(&str, &str)] = &[
    ("!COMMAND", "run a shell command"),
    (
        "/agents [list|ID|show ID|stop ID|kill ID|pause ID|resume ID]",
        "the agents tree and its controls (also /tasks)",
    ),
    (
        "/approvals [manual|smart|off|forget|allow …] [--save]",
        "who answers approvals: you, a screening model, or nobody; kept rules",
    ),
    (
        "/autoprune [DAYS|off] [--save]",
        "delete conversations untouched that long at start",
    ),
    (
        "/backup [snapshot|list|verify|restore|export|import] …",
        "back up, export or import the data directory and conversations",
    ),
    ("/bg PROMPT", "run a prompt in a background conversation"),
    (
        "/blueprint [NAME] [SLOT=VALUE …]",
        "set up an automation from a template (also /bp)",
    ),
    (
        "/branch [TITLE]",
        "continue in a copy of this conversation (also /fork)",
    ),
    (
        "/browser [connect|disconnect|status]",
        "the browser the browser tools drive",
    ),
    (
        "/btw QUESTION",
        "ask a side question without interrupting the work",
    ),
    (
        "/bundles",
        "skill bundles: /NAME turns a bundle's skills on",
    ),
    (
        "/busy [queue|steer|interrupt] [--save]",
        "what a message typed during a turn does",
    ),
    (
        "/compress [here N] [--preview] [FOCUS]",
        "summarise older messages, keeping the last N exchanges",
    ),
    (
        "/config [set chat.KEY VALUE|path]",
        "the configuration in use",
    ),
    ("/context", "what fills the context window (also /ctx)"),
    (
        "/copy [N]",
        "copy the last answer (or the Nth last) to the clipboard",
    ),
    (
        "/cron [list|add|remove|pause|resume|run] …",
        "scheduled jobs",
    ),
    ("/curator [status|run]", "upkeep of skills the agent wrote"),
    (
        "/debug",
        "a report for a bug: versions, settings and counts, no content",
    ),
    (
        "/diff [staged|all|session] [--stat] [PATH…]",
        "changes in the workspace",
    ),
    (
        "/emergency [stop [REASON]|resume]",
        "stop every agent on every surface until resumed",
    ),
    (
        "/fast [on|off|TIER|status] [--save]",
        "the provider's faster service tier",
    ),
    ("/footer [on|off]", "the gateway's reply footer"),
    (
        "/goal [TEXT|add|remove|pause|resume|clear|status]",
        "a goal the agent works on turn after turn",
    ),
    (
        "/handoff PLATFORM",
        "move this conversation to a messaging platform",
    ),
    (
        "/history [N]",
        "this conversation so far (the last N messages)",
    ),
    ("/image PATH", "attach an image to your next message"),
    (
        "/init [NOTES]",
        "write AGENTS.md from a look at the repository",
    ),
    ("/insights [DAYS]", "usage by day and model"),
    ("/kanban …", "the task board"),
    (
        "/login [NAME] [--device]",
        "sign in to a provider (browser or device code); alone: keys and sign-ins",
    ),
    (
        "/loop [EVERY] PROMPT [--times N] [--until TEXT]",
        "repeat a prompt; /loop status|pause|resume|stop",
    ),
    (
        "/mcp [add|remove|login|logout|test|presets|configure|scan] …",
        "manage MCP servers",
    ),
    ("/mute [DURATION]", "silence the gateway in this chat"),
    ("/palette", "pick a command from a list (also Ctrl+P)"),
    ("/paste", "attach the image on the clipboard (also Ctrl+V)"),
    ("/pause [off|REASON]", "stop new work until /pause off"),
    (
        "/pet [NAME|off|list] [--save]",
        "a mascot for the status line",
    ),
    (
        "/platforms [list|pause NAME|resume NAME]",
        "messaging platforms",
    ),
    (
        "/processes [show ID|kill ID]",
        "the agent's background commands (also /ps)",
    ),
    (
        "/profile [list|use NAME|create NAME]",
        "configuration profiles",
    ),
    (
        "/prompt [TEXT]",
        "write the message in your editor (also /compose, Ctrl+G)",
    ),
    (
        "/queue [PROMPT|list|edit N TEXT|rm N|move A B|clear]",
        "prompts that run after this turn (also /q)",
    ),
    (
        "/reasoning [low|medium|high|default|show|hide|full] [--save]",
        "how much the model reasons, and whether it shows",
    ),
    ("/redraw", "repaint the screen"),
    (
        "/refine [FOCUS]",
        "save what this conversation taught to memory and skills now",
    ),
    (
        "/reload [mcp|skills|config]",
        "read the configuration, MCP servers and skills again",
    ),
    ("/restart", "restart the messaging gateway"),
    (
        "/review [INSTRUCTIONS]",
        "have an independent reviewer check the work",
    ),
    (
        "/rewind browse | prompt N [--fork]",
        "go back to an earlier prompt to edit it (Esc Esc)",
    ),
    (
        "/save [md|json|html] [FILE] [redact]",
        "export this conversation",
    ),
    ("/sethome", "make this chat the gateway's home channel"),
    ("/skin [NAME] [--save]", "the colours of the chat"),
    ("/start", "answer a platform's start message"),
    (
        "/statusbar [on|off|battery on|off] [--save]",
        "the status line (also /sb)",
    ),
    ("/steer TEXT", "add a message to the running turn (also /s)"),
    ("/stop", "stop the turn and this session's background work"),
    ("/suggestions [accept N|dismiss N]", "suggested automations"),
    (
        "/timestamps [on|off] [--save]",
        "the time before each message (also /ts)",
    ),
    ("/title [TEXT]", "name this conversation"),
    (
        "/tools [list|disable|enable] [NAME…]",
        "the tools offered to the model",
    ),
    ("/toolsets", "groups of tools, for /tools"),
    ("/topic [off|ID]", "the gateway's topic sessions"),
    ("/update [--check]", "update Starlings"),
    ("/usage", "tokens, cost and rate limits"),
    (
        "/vault [status|unlock|lock]",
        "the encrypted vault of saved logins and keys",
    ),
    (
        "/verbose [off|new|all|verbose] [--save]",
        "how much of the tools' work is shown",
    ),
    ("/version", "the version of Starlings (also /v)"),
    (
        "/voice [on|off|tts|status]",
        "voice input and spoken answers",
    ),
    ("/wake [on|off|status]", "the wake word"),
    ("/whoami", "who you are to this session and what you may do"),
    (
        "/worktree [new [NAME]|list|prune]",
        "git worktrees for side work",
    ),
    (
        "/yolo",
        "approve every tool call a user may approve (toggle)",
    ),
];

/// Every command of the interactive clients: [`crate::commands::COMMANDS`]
/// and [`COMMANDS`], with `/quit` last.
pub fn catalog() -> &'static [(&'static str, &'static str)] {
    static CATALOG: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let (quit, mut all): (Vec<_>, Vec<_>) = crate::commands::COMMANDS
            .iter()
            .chain(COMMANDS)
            .map(|(usage, description)| (*usage, starlings_i18n::tr(description)))
            .partition(|(usage, _)| usage.starts_with("/quit"));
        all.sort_by_key(|(usage, _)| usage.trim_start_matches(['/', '!']).to_lowercase());
        all.extend(quit);
        all
    })
}

/// Whether a command of this module changes the conversation, so it cannot
/// run while a turn does.
pub fn needs_idle(name: &str) -> bool {
    matches!(
        name,
        "/branch" | "/fork" | "/init" | "/learn" | "/review" | "/moa" | "/personality"
    )
}

/// An image waiting to go with the next message.
#[derive(Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub media_type: String,
    pub bytes: Arc<Vec<u8>>,
}

/// What a command asks the client itself to do.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientEffect {
    /// Repaint the screen.
    Redraw,
    /// Open the editor on `text`; what is saved is sent as a message.
    Compose { text: String },
    /// Put `text` on the clipboard.
    Copy(String),
    /// Offer these entries to pick from.
    Choose { title: String, items: Vec<Choice> },
    /// Add `text` to the running turn, or send it when none runs.
    Steer(String),
    /// Stop the running turn.
    Stop,
    /// An image was attached: show it where the terminal can.
    Attached { name: String },
}

impl ClientEffect {
    /// The effect as the desktop and web clients receive it.
    pub fn json(&self) -> serde_json::Value {
        use serde_json::json;
        match self {
            Self::Redraw => json!({"kind": "redraw"}),
            Self::Compose { text } => json!({"kind": "compose", "text": text}),
            Self::Copy(text) => json!({"kind": "copy", "text": text}),
            Self::Choose { title, items } => json!({
                "kind": "choose",
                "title": title,
                "items": items.iter().map(|item| json!({
                    "label": item.label,
                    "detail": item.detail,
                    "run": match &item.run {
                        starlings_tui::chat::ChoiceRun::Resume(thread) => json!({"resume": thread}),
                        starlings_tui::chat::ChoiceRun::Command(line) => json!({"command": line}),
                        starlings_tui::chat::ChoiceRun::Draft(text) => json!({"draft": text}),
                    },
                })).collect::<Vec<_>>(),
            }),
            Self::Steer(text) => json!({"kind": "steer", "text": text}),
            Self::Stop => json!({"kind": "stop"}),
            Self::Attached { name } => json!({"kind": "attached", "name": name}),
        }
    }
}

/// What the commands keep between lines.
pub struct State {
    pub settings: ChatSettings,
    /// Why `[chat]` was not used, shown once.
    pub warning: Option<String>,
    /// The configuration `--save` writes to; `None` keeps nothing.
    pub config_path: Option<PathBuf>,
    pub queue: VecDeque<String>,
    pub goal: Option<work::Goal>,
    pub repeat: Option<work::Repeat>,
    pub background: Vec<work::Background>,
    /// Lines to show at the next chance (finished background work).
    pub notices: Vec<String>,
    pub attachments: Vec<Attachment>,
    /// `!command` output since the last message, for the model.
    pub shell_context: Vec<String>,
    /// `/pause`: why no new work starts.
    pub paused: Option<String>,
    pub disabled_tools: BTreeSet<String>,
    /// Text for the input, set by a command (an earlier prompt to edit).
    pub draft: Option<String>,
    /// The system prompt before a personality was added.
    pub base_prompt: Option<String>,
    pub personality: Option<String>,
    /// What the turn that just ran was for.
    pub last_work: work::Kind,
    pub next_background: u64,
    pub started: Instant,
    /// Stand-ins for the system's programs (tests): the clipboard writer,
    /// the clipboard image reader, `starlings`.
    pub clipboard_program: Option<Vec<String>>,
    pub image_program: Option<Vec<String>>,
    pub starlings_program: Option<PathBuf>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            settings: ChatSettings::default(),
            warning: None,
            config_path: None,
            queue: VecDeque::new(),
            goal: None,
            repeat: None,
            background: Vec::new(),
            notices: Vec::new(),
            attachments: Vec::new(),
            shell_context: Vec::new(),
            paused: None,
            disabled_tools: BTreeSet::new(),
            draft: None,
            base_prompt: None,
            personality: None,
            last_work: work::Kind::User,
            next_background: 1,
            started: Instant::now(),
            clipboard_program: None,
            image_program: None,
            starlings_program: None,
        }
    }
}

/// The session's [`State`], shared with the tasks it starts.
#[derive(Clone, Default)]
pub struct Session(Arc<Mutex<State>>);

impl Session {
    /// A session with the `[chat]` settings of `config`; `--save` writes
    /// nothing.
    pub fn new(config: &Config) -> Self {
        let (settings, warning) = ChatSettings::from_config(config);
        Self(Arc::new(Mutex::new(State {
            settings,
            warning,
            ..State::default()
        })))
    }

    /// [`new`](Self::new), with `--save` writing to the configuration at
    /// `path`.
    pub fn persistent(config: &Config, path: PathBuf) -> Self {
        let session = Self::new(config);
        session.lock().config_path = Some(path);
        session
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The settings now.
    pub fn settings(&self) -> ChatSettings {
        self.lock().settings.clone()
    }

    /// How the chat shows things, from the settings (the battery's charge
    /// is the client's to add).
    pub fn display(&self) -> Display {
        let settings = self.settings();
        Display {
            timestamps: settings.timestamps,
            statusbar: settings.statusbar,
            verbosity: settings.verbosity(),
            reasoning: settings.reasoning_view(),
            busy: settings.busy_mode(),
            // Read by the client, which keeps it for a while.
            battery: None,
            pet: display::pet_faces(&settings.pet),
            attention: settings.bell || settings.notify,
            push_to_talk: starlings_tui::chat::Key::parse(&settings.push_to_talk),
        }
    }

    /// The skin of the settings; an unknown or broken one is the default.
    pub fn theme(&self) -> Theme {
        display::theme(&self.settings()).unwrap_or_default()
    }

    /// Lines the chat shows above the input: the goal, the loop, queued
    /// prompts, background work, attachments.
    pub fn panels(&self, now: Instant) -> Vec<StyledLine> {
        work::panels(&self.lock(), now)
    }

    /// Lines waiting to be shown, taken.
    pub fn take_notices(&self) -> Vec<String> {
        std::mem::take(&mut self.lock().notices)
    }

    /// Text a command left for the input, taken.
    pub fn take_draft(&self) -> Option<String> {
        self.lock().draft.take()
    }

    /// The images attached for the next message, taken.
    pub fn take_attachments(&self) -> Vec<Attachment> {
        std::mem::take(&mut self.lock().attachments)
    }

    /// Save the settings when `save` is asked for. The words to add to the
    /// command's answer.
    fn keep(&self, save: bool) -> String {
        if !save {
            return String::new();
        }
        let (path, settings) = {
            let state = self.lock();
            (state.config_path.clone(), state.settings.clone())
        };
        match path {
            None => " Not saved: this session has no configuration file.".into(),
            Some(path) => match settings::save(&path, &settings) {
                Ok(()) => format!(" Saved to {}.", path.display()),
                Err(error) => format!(" Not saved: {error}"),
            },
        }
    }
}

pub use info::title_of;

/// The session moved to another conversation (`/clear`, `/resume`,
/// `/branch`): what belonged to the old one is dropped, and the
/// personality of the settings is given to the new one.
pub async fn entered(chat: &Chat) {
    let personality = {
        let mut state = chat.session.lock();
        state.goal = None;
        state.disabled_tools.clear();
        state.attachments.clear();
        state.personality = None;
        state.settings.personality.clone()
    };
    if !personality.is_empty() {
        let _ = control::apply_personality(chat, Some(&personality)).await;
    }
}

/// What a client does once when it starts on `chat`: the personality of
/// the settings, and pruning old conversations when that is on. The lines
/// to show.
pub async fn startup(chat: &Chat) -> Vec<String> {
    let (warning, personality, days) = {
        let mut state = chat.session.lock();
        (
            state.warning.take(),
            state.settings.personality.clone(),
            state.settings.autoprune_days,
        )
    };
    let mut shown: Vec<String> = warning.into_iter().collect();
    if !personality.is_empty() {
        if let Err(error) = control::apply_personality(chat, Some(&personality)).await {
            shown.push(format!("chat.personality: {error}"));
        }
    }
    if days > 0 {
        let pruned = control::prune(chat, days).await;
        if pruned > 0 {
            shown.push(format!(
                "Deleted {pruned} conversation(s) untouched for {days} day(s) (chat.autoprune_days)."
            ));
        }
    }
    shown
}

/// `input` as the model receives it: the output of `!command`s run since
/// the last message, the text of its `@path` and `@url` references, and
/// the images attached. The lines say what was added.
pub async fn prepare(chat: &Chat, input: &str) -> (String, Vec<Attachment>, Vec<String>) {
    let settings = chat.session.settings();
    let mut images = chat.session.take_attachments();
    let mut notes = Vec::new();
    let mut text = input.to_string();
    if settings.references && input.contains('@') {
        let expanded = refs::expand(
            input,
            chat.workspace.as_deref(),
            settings.reference_max_bytes,
        )
        .await;
        text = expanded.text;
        notes = expanded.notes;
        images.extend(expanded.images);
    }
    let text = control::with_shell_context(&chat.session, &text);
    images.truncate(kernel::vision::MAX_IMAGES_PER_REQUEST);
    (text, images, notes)
}

pub use control::remember_always;

/// What the line REPL does with a [`ClientEffect`]: lines to print, and a
/// prompt to run next.
pub fn plain_effect(chat: &Chat, effect: ClientEffect) -> (Vec<String>, Option<String>) {
    match effect {
        ClientEffect::Redraw | ClientEffect::Stop | ClientEffect::Attached { .. } => {
            (Vec::new(), None)
        }
        ClientEffect::Compose { text } => {
            let editor = host::editor_command(&chat.session.settings().editor);
            match host::compose(&editor, &text) {
                Ok(written) if written.is_empty() => (
                    vec!["The message was empty; nothing was sent.".into()],
                    None,
                ),
                Ok(written) => (Vec::new(), Some(written)),
                Err(error) => (vec![error], None),
            }
        }
        ClientEffect::Copy(text) => {
            let program = chat.session.lock().clipboard_program.clone();
            // The terminal's clipboard, where it takes OSC 52.
            eprint!("{}", host::osc52(&text));
            match host::clipboard_copy(&text, program.as_deref()) {
                Ok(_) => (Vec::new(), None),
                Err(_) => (
                    vec![
                        "(sent to the terminal's clipboard; no clipboard program was found)".into(),
                    ],
                    None,
                ),
            }
        }
        ClientEffect::Choose { title, items } => {
            let mut shown = vec![title];
            for item in &items {
                shown.push(format!(
                    "  {}  {}{}",
                    item.label,
                    item.detail,
                    match &item.run {
                        starlings_tui::chat::ChoiceRun::Command(line) => format!("  [{line}]"),
                        _ => String::new(),
                    }
                ));
            }
            (shown, None)
        }
        ClientEffect::Steer(text) => (Vec::new(), Some(text)),
    }
}

pub(crate) fn text(text: impl Into<String>) -> Outcome {
    lines(text.into().lines().map(str::to_string).collect())
}

pub(crate) fn lines(lines: Vec<String>) -> Outcome {
    Outcome {
        lines,
        effect: Effect::None,
    }
}

pub(crate) fn client(lines: Vec<String>, effect: ClientEffect) -> Outcome {
    Outcome {
        lines,
        effect: Effect::Client(effect),
    }
}

pub(crate) fn turn(lines: Vec<String>, prompt: impl Into<String>) -> Outcome {
    Outcome {
        lines,
        effect: Effect::Turn(prompt.into()),
    }
}

/// `words` without `--save` (or `--global`), and whether it was there.
pub(crate) fn save_flag<'a>(words: &[&'a str]) -> (Vec<&'a str>, bool) {
    let rest: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| !matches!(*word, "--save" | "--global"))
        .collect();
    let save = rest.len() != words.len();
    (rest, save)
}

/// `on`/`off` (or nothing, which flips `current`).
pub(crate) fn toggle(word: Option<&str>, current: bool) -> Option<bool> {
    match word {
        None | Some("toggle") => Some(!current),
        Some("on" | "true" | "yes") => Some(true),
        Some("off" | "false" | "no") => Some(false),
        _ => None,
    }
}

/// The catalog lines `/help` prints, filtered by `filter`.
fn help(filter: &str) -> Outcome {
    let filter = filter.to_lowercase();
    let mut shown: Vec<String> = catalog()
        .iter()
        .filter(|(usage, description)| {
            usage.to_lowercase().contains(&filter) || description.to_lowercase().contains(&filter)
        })
        .map(|(usage, description)| {
            format!("{}{description}", starlings_tui::chat::column(usage, 30))
        })
        .collect();
    for (_, extension) in ext::all() {
        for (usage, description) in extension.commands() {
            if usage.to_lowercase().contains(&filter)
                || description.to_lowercase().contains(&filter)
            {
                shown.push(format!(
                    "{}{description}",
                    starlings_tui::chat::column(&usage, 30)
                ));
            }
        }
    }
    if shown.is_empty() {
        return text(format!("No command mentions {filter}."));
    }
    lines(shown)
}

/// Run `line` when it is one of this module's: `!command`, a command of
/// [`COMMANDS`], an extension to a command of [`crate::commands`], a quick
/// command, a skill bundle, a skill or a plugin command. `None` leaves it
/// to [`Chat::run`].
pub async fn run(chat: &mut Chat, line: &str) -> Option<Outcome> {
    let line = line.trim();
    if let Some(command) = line.strip_prefix('!') {
        return Some(control::shell(chat, command.trim()).await);
    }
    let name = line.split_whitespace().next()?;
    if !name.starts_with('/') {
        return None;
    }
    let argument = line[name.len()..].trim();
    let words: Vec<&str> = argument.split_whitespace().collect();
    let paused = chat.session.lock().paused.clone();
    if let Some(reason) = paused {
        if work::starts_work(name) {
            return Some(text(format!(
                "Paused ({reason}): no new work starts. /pause off resumes."
            )));
        }
    }
    Some(match name {
        "/help" | "/?" => help(argument),
        // ---- the work controls ----
        "/queue" | "/q" if !argument.is_empty() || name == "/queue" => work::queue(chat, argument),
        "/goal" => work::goal(chat, argument),
        "/loop" => work::repeat(chat, argument),
        "/bg" | "/background" => work::background(chat, argument).await,
        "/btw" => work::side_question(chat, argument).await,
        "/agents" | "/tasks" => overlays::agents(chat, &words).await,
        "/steer" | "/s" => {
            if argument.is_empty() {
                text("Use: /steer TEXT")
            } else {
                client(Vec::new(), ClientEffect::Steer(argument.to_string()))
            }
        }
        "/stop" => work::stop(chat).await,
        "/processes" | "/ps" => work::processes(chat, &words).await,
        "/pause" => work::pause(chat, argument),
        // ---- how the chat shows things ----
        "/redraw" => client(Vec::new(), ClientEffect::Redraw),
        "/skin" | "/theme" => display::skin(chat, &words),
        "/statusbar" | "/sb" => display::statusbar(chat, &words),
        "/timestamps" | "/ts" => display::timestamps(chat, &words),
        "/verbose" => display::verbose(chat, &words),
        "/busy" => display::busy(chat, &words),
        "/pet" => display::pet(chat, &words),
        "/palette" => display::palette(),
        "/model" if words.is_empty() || words == ["pick"] => display::model_picker(chat).await,
        // ---- the conversation ----
        "/history" => info::history(chat, &words).await,
        "/save" | "/export" => info::save(chat, &words).await,
        "/title" => info::title(chat, argument),
        "/copy" => info::copy(chat, &words).await,
        "/context" | "/ctx" => info::context(chat).await,
        "/usage" => info::usage(chat),
        "/insights" => info::insights(chat, &words),
        "/debug" => info::debug(chat).await,
        "/vault" => control::vault(chat, &words),
        "/whoami" => info::whoami(chat),
        "/version" | "/v" => text(format!("Starlings {}", env!("CARGO_PKG_VERSION"))),
        "/config" => info::config(chat, argument),
        "/diff" => info::diff(chat, &words).await,
        "/worktree" => info::worktree(chat, &words).await,
        "/learning" | "/memory-graph" => info::journey(chat, argument).await,
        // The plugins workstream owns these: `commands.rs` runs them.
        "/plugins" | "/personality" | "/journey" | "/learn" => return None,
        "/login" => info::login(chat, &words).await,
        // ---- the agent ----
        "/prompt" | "/compose" => client(
            Vec::new(),
            ClientEffect::Compose {
                text: argument.to_string(),
            },
        ),
        "/branch" | "/fork" => control::branch(chat, argument).await,
        "/rewind" if matches!(words.first(), Some(&("browse" | "prompt"))) => {
            control::rewind(chat, &words).await
        }
        "/compress" | "/compact"
            if matches!(words.first(), Some(&("here" | "--preview" | "--dry-run")))
                || words.contains(&"--preview") =>
        {
            control::compress(chat, &words).await
        }
        "/tools" => control::tools(chat, &words).await,
        "/toolsets" => control::toolsets(chat).await,
        "/approvals" => control::approvals(chat, &words),
        "/yolo" => control::yolo(chat),
        "/reasoning" => control::reasoning(chat, &words).await,
        "/emergency" => control::emergency(chat, &words),
        "/fast" => control::fast(chat, name, argument).await,
        "/reload" => control::reload(chat, &words).await,
        "/autoprune" => control::autoprune(chat, &words),
        "/image" => control::image(chat, argument),
        "/paste" => control::paste(chat),
        "/init" => control::init(chat, argument),
        "/refine" => control::refine(chat, argument).await,
        "/review" => control::review(chat, argument).await,
        "/curator" => control::curator(chat, &words),
        "/bundles" => control::bundles(chat),
        // ---- features with a command line of their own, or built elsewhere ----
        // The skills hub is built in: `commands.rs` runs it.
        "/skills" if !words.is_empty() => return None,
        // Listing and changes to the running servers are built in:
        // `commands.rs` runs them.
        "/mcp"
            if !matches!(
                words.first(),
                None | Some(&("list" | "tools" | "enable" | "disable" | "restart" | "reload"))
            ) =>
        {
            fronts::mcp(chat, &words).await
        }
        "/cron" | "/jobs" => fronts::cron(chat, &words).await,
        "/backup" => fronts::backup(chat, &words).await,
        "/profile" => fronts::profile(chat, &words).await,
        "/update" => fronts::update(chat, &words).await,
        "/platforms" => fronts::platforms(chat, &words, argument).await,
        "/suggestions" | "/suggest" | "/blueprint" | "/bp" => {
            fronts::extension(chat, ext::Feature::Cron, name, argument, "Scheduled jobs are /cron.").await
        }
        "/voice" | "/wake" => fronts::voice(chat, name, &words, argument).await,
        // Mixtures of agents are built in: `commands.rs` runs them.
        "/moa" => return None,
        "/kanban" => fronts::extension(chat, ext::Feature::Board, name, argument, "").await,
        "/browser" => fronts::browser(chat, &words, argument).await,
        "/handoff" | "/restart" | "/sethome" | "/topic" | "/footer" | "/mute" | "/start" => {
            fronts::extension(
                chat,
                ext::Feature::Gateway,
                name,
                argument,
                "It is a command of a chat on a messaging platform; `starlings gateway` runs them (docs/GATEWAY.md).",
            )
            .await
        }
        _ => return fronts::custom(chat, name, argument).await,
    })
}

/// The id `/resume` and the pickers show for `thread`.
pub(crate) fn short(thread: AgentId) -> String {
    thread.to_string().chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_in_the_table_is_handled() {
        let source = include_str!("mod.rs");
        let body = &source[source.find("Some(match name {").unwrap()..];
        for (usage, _) in COMMANDS {
            let name = usage.split_whitespace().next().unwrap();
            if name == "!COMMAND" {
                continue;
            }
            assert!(
                body.contains(&format!("\"{name}\"")),
                "{name} is not handled"
            );
        }
    }

    #[test]
    fn the_catalog_is_sorted_with_quit_last_and_no_command_twice() {
        let catalog = catalog();
        assert!(catalog.last().unwrap().0.starts_with("/quit"));
        let mut names: Vec<&str> = catalog
            .iter()
            .map(|(usage, _)| usage.split_whitespace().next().unwrap())
            .collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        // /compress, /mcp, /rewind and /skills are listed twice on purpose:
        // the base command and what this module adds to it.
        assert_eq!(count - names.len(), 4, "{names:?}");
        assert!(count > 90);
    }

    #[test]
    fn flags_and_toggles_parse() {
        assert_eq!(save_flag(&["ocean", "--save"]), (vec!["ocean"], true));
        assert_eq!(save_flag(&["ocean"]), (vec!["ocean"], false));
        assert_eq!(toggle(None, false), Some(true));
        assert_eq!(toggle(Some("off"), true), Some(false));
        assert_eq!(toggle(Some("maybe"), true), None);
    }
}
