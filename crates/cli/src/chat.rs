//! The interactive chat client: what `starlings` runs on a terminal.
//!
//! The screen is the [`starlings_tui::chat`] view; this module is its event
//! loop. Every prompt is a turn on the in-process conversation hub, exactly
//! as in the line REPL, so the syscall gate, approvals, budgets and receipts
//! are the kernel's own. Turns, steering, interrupts and answers run as tasks
//! and report back over a channel, so the screen keeps drawing while the
//! agent works.

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use harness_server::{ConversationHub, LocalEvent};
use kernel::conversation::{ClientCapabilities, TurnItem, TurnMode};
use kernel::drivers::sound::VoiceSettings;
use kernel::AgentId;
use starlings_sdk::TurnEvent;
use starlings_tui::chat::{
    banner, transcript, ChatAction, ChatUpdate, ChatView, Input, Painter, SessionEntry, StatusInfo,
    StyledLine, Theme, Tone,
};
use tokio::sync::mpsc;

use crate::commands::{self, Chat, Effect};
use crate::voice_cmd::VoiceMode;

/// The shortest time between two frames of a streaming update (60 a second).
const FRAME: Duration = Duration::from_millis(16);

/// What the terminal sends: a key or paste, or a new size.
pub type TermEvent = Result<Input, (u16, u16)>;

/// How the chat starts.
pub struct Options {
    pub version: &'static str,
    pub mode: TurnMode,
    /// Where typed input is remembered between sessions.
    pub history: Option<PathBuf>,
    /// Start by continuing the conversation's saved orchestrated run.
    pub continue_run: bool,
    pub theme: Theme,
}

/// The status line's figures for `chat`.
pub fn status(chat: &Chat) -> StatusInfo {
    let (tokens, cost) = chat.usage();
    StatusInfo {
        model: chat.model.clone(),
        tokens,
        cost,
        context: chat.context(),
        orchestrated: chat.orchestrated,
        dry_run: chat.dry_run,
    }
}

fn start_turn(
    hub: &ConversationHub,
    thread: AgentId,
    input: String,
    mode: TurnMode,
    updates: &mpsc::UnboundedSender<ChatUpdate>,
    voice: (Arc<VoiceMode>, VoiceSettings),
) {
    let hub = hub.clone();
    let updates = updates.clone();
    tokio::spawn(async move {
        let mut turn = match hub
            .start_local_turn(thread, input, mode, ClientCapabilities::interactive())
            .await
        {
            Ok(turn) => turn,
            Err(error) => {
                let _ = updates.send(ChatUpdate::TurnEnded {
                    error: Some(error.message),
                    cost: None,
                });
                return;
            }
        };
        let _ = updates.send(ChatUpdate::TurnOpened {
            turn_id: turn.turn_id().to_string(),
        });
        let mut answer = String::new();
        while let Some(event) = turn.next().await {
            if let LocalEvent::Item(TurnItem::TurnCompleted { content, .. }) = &event {
                answer.clone_from(content);
            }
            let event = match event {
                LocalEvent::Item(item) => TurnEvent::Item(item),
                LocalEvent::Request(request) => TurnEvent::Request(request),
            };
            let _ = updates.send(ChatUpdate::Turn(Box::new(event)));
        }
        let error = turn
            .outcome()
            .is_none()
            .then(|| "the turn ended without a result".to_string());
        let _ = updates.send(ChatUpdate::TurnEnded { error, cost: None });
        voice.0.reply(&voice.1, &answer);
    });
}

fn command_lines(lines: Vec<String>) -> Vec<StyledLine> {
    lines
        .into_iter()
        .map(|line| StyledLine::toned(line, Tone::Dim).hang(4))
        .collect()
}

fn session_entries(sessions: Vec<commands::Session>) -> Vec<SessionEntry> {
    sessions
        .into_iter()
        .map(|session| SessionEntry {
            thread_id: session.thread.to_string(),
            title: session.title,
            when: commands::when(&session.updated),
            current: session.current,
        })
        .collect()
}

/// Remembered input, oldest first: one JSON string per line.
fn load_history(path: &PathBuf) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut entries: Vec<String> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let skip = entries.len().saturating_sub(1_000);
    entries.drain(..skip);
    entries
}

fn append_history(path: &PathBuf, entries: &[String]) {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Ok(mut file) = options.open(path) {
        for entry in entries {
            if let Ok(line) = serde_json::to_string(entry) {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

struct Loop<'a, W: Write> {
    chat: Chat,
    view: ChatView,
    painter: Painter,
    out: &'a mut W,
    theme: Theme,
    mode: TurnMode,
    updates: mpsc::UnboundedSender<ChatUpdate>,
    /// An interrupt asked for before the turn's id was known.
    interrupt_pending: bool,
    history: Option<PathBuf>,
    remembered: usize,
    peripherals: Vec<String>,
}

impl<W: Write> Loop<'_, W> {
    fn paint(&mut self) -> io::Result<()> {
        let frame = self.view.frame(self.painter.width(), Instant::now());
        self.painter.paint(&mut *self.out, &self.theme, &frame)
    }

    fn refresh_status(&mut self) {
        self.chat.refresh_model();
        self.view.status = status(&self.chat);
    }

    /// Persist what was typed since the last call.
    fn remember_input(&mut self) {
        let entries = self.view.editor.history();
        if entries.len() > self.remembered {
            if let Some(path) = &self.history {
                append_history(path, &entries[self.remembered..]);
            }
            self.remembered = entries.len();
        }
    }

    /// Fold in an update; `Some` is a queued message to send next.
    fn update(&mut self, mut update: ChatUpdate) -> Option<ChatAction> {
        let opened = matches!(update, ChatUpdate::TurnOpened { .. });
        if let ChatUpdate::TurnEnded { cost, .. } = &mut update {
            // The turn's cost: what this conversation's total grew by.
            let before = self.view.status.cost;
            self.refresh_status();
            *cost = match (before, self.view.status.cost) {
                (Some((before, _)), Some((after, estimated))) => {
                    Some(((after - before).max(0.0), estimated))
                }
                (None, after) => after,
                _ => None,
            };
            self.peripherals.clear();
        }
        let next = self.view.apply(update, Instant::now());
        if opened && std::mem::take(&mut self.interrupt_pending) {
            if let Some(turn_id) = self.view.turn_id().map(str::to_string) {
                self.interrupt(turn_id);
            }
        }
        next
    }

    fn interrupt(&self, turn_id: String) {
        let hub = self.chat.hub.clone();
        let thread = self.chat.thread;
        tokio::spawn(async move {
            let _ = hub.interrupt_turn(thread, turn_id).await;
        });
    }

    /// Apply a command's effect. `true` to exit.
    async fn effect(&mut self, effect: Effect) -> bool {
        match effect {
            Effect::None => {}
            Effect::Exit => return true,
            Effect::Turn(input) => {
                let action = self.view.start(input, Instant::now());
                let _ = Box::pin(self.perform(action)).await;
            }
            Effect::Pick(sessions) => {
                let _ = self.view.apply(
                    ChatUpdate::Sessions(session_entries(sessions)),
                    Instant::now(),
                );
            }
            Effect::Switched { history, new } => {
                let thread = self.chat.thread.to_string();
                let lines = if new {
                    vec![
                        StyledLine::new(),
                        StyledLine::toned(
                            format!("── new conversation {} ──", &thread[..8]),
                            Tone::Dim,
                        ),
                    ]
                } else {
                    transcript(&thread, &history)
                };
                let _ = self.view.apply(
                    ChatUpdate::Reset {
                        thread_id: thread,
                        lines,
                    },
                    Instant::now(),
                );
            }
        }
        false
    }

    /// Perform a view action. `Ok(true)` to exit.
    async fn perform(&mut self, action: ChatAction) -> io::Result<bool> {
        match action {
            ChatAction::Submit(input) => start_turn(
                &self.chat.hub,
                self.chat.thread,
                input,
                self.mode,
                &self.updates,
                (Arc::clone(&self.chat.voice), self.chat.config.voice.clone()),
            ),
            ChatAction::Steer { turn_id, text } => {
                let (hub, thread, updates) = (
                    self.chat.hub.clone(),
                    self.chat.thread,
                    self.updates.clone(),
                );
                tokio::spawn(async move {
                    if !matches!(
                        hub.steer_turn(thread, turn_id, text.clone()).await,
                        Ok(true)
                    ) {
                        let _ = updates.send(ChatUpdate::SteerRefused(text));
                    }
                });
            }
            ChatAction::Interrupt { turn_id } => {
                // A peripheral in use is revoked first; the next interrupt
                // stops the turn.
                if let Some(text) = crate::peripheral::revoke_active(&self.chat.kernel) {
                    self.view.notice(text);
                } else {
                    match turn_id {
                        Some(turn_id) => self.interrupt(turn_id),
                        None => self.interrupt_pending = true,
                    }
                }
            }
            ChatAction::Answer { request_id, answer } => {
                let (hub, thread, updates) = (
                    self.chat.hub.clone(),
                    self.chat.thread,
                    self.updates.clone(),
                );
                tokio::spawn(async move {
                    if let Err(error) = hub.answer(thread, request_id, answer).await {
                        let _ = updates.send(ChatUpdate::AnswerRefused(error.message));
                    }
                });
            }
            ChatAction::Command(line) => {
                let name = line.split_whitespace().next().unwrap_or("").to_string();
                if self.view.in_turn() && commands::needs_idle(&name) {
                    self.view.notice(format!(
                        "{name} waits until the turn ends (Esc interrupts it)"
                    ));
                    return Ok(false);
                }
                self.view.notice(format!("{name}…"));
                self.paint()?;
                let outcome = self.chat.run(&line).await;
                self.view.notice(String::new());
                if let Some(outcome) = outcome {
                    let _ = self.view.apply(
                        ChatUpdate::Lines(command_lines(outcome.lines)),
                        Instant::now(),
                    );
                    if self.effect(outcome.effect).await {
                        return Ok(true);
                    }
                }
                self.refresh_status();
            }
            ChatAction::Resume(thread) => {
                let outcome = match thread.parse() {
                    Ok(thread) => self.chat.switch_to(thread).await,
                    Err(_) => return Ok(false),
                };
                let _ = self.view.apply(
                    ChatUpdate::Lines(command_lines(outcome.lines)),
                    Instant::now(),
                );
                self.effect(outcome.effect).await;
                self.refresh_status();
            }
            ChatAction::ClearScreen => self.painter.clear_screen(&mut *self.out)?,
            ChatAction::Quit => return Ok(true),
        }
        Ok(false)
    }

    /// Show a peripheral that came into use during the turn.
    fn peripherals(&mut self) {
        let now = crate::peripheral::in_use(&self.chat.kernel);
        for line in now.iter().filter(|line| !self.peripherals.contains(*line)) {
            self.view
                .commit(StyledLine::toned(line.clone(), Tone::Warn));
        }
        self.peripherals = now;
    }
}

/// Run the chat on `chat` until the user leaves. `input` delivers the
/// terminal's keys, pastes and resizes; frames are written to `out`, a
/// terminal of `size` columns and rows.
pub async fn run<W: Write>(
    chat: Chat,
    options: Options,
    mut input: mpsc::UnboundedReceiver<TermEvent>,
    out: &mut W,
    size: (u16, u16),
) -> io::Result<Chat> {
    let (updates, mut updates_rx) = mpsc::unbounded_channel();
    let mut view = ChatView::new(chat.thread.to_string(), commands::COMMANDS);
    let mut remembered = 0;
    if let Some(path) = &options.history {
        for entry in load_history(path) {
            view.editor.remember(&entry);
        }
        remembered = view.editor.history().len();
    }
    let workspace = chat
        .workspace
        .as_ref()
        .map(|path| {
            let home = dirs::home_dir().unwrap_or_default();
            match path.strip_prefix(&home) {
                Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
                _ => path.display().to_string(),
            }
        })
        .unwrap_or_else(|| "managed".into());
    for line in banner(
        options.version,
        &chat.model,
        &chat.provider,
        &workspace,
        &chat.thread.to_string(),
    ) {
        view.commit(line);
    }
    let mut session = Loop {
        chat,
        view,
        painter: Painter::new(size.0, size.1),
        out,
        theme: options.theme,
        mode: options.mode,
        updates,
        interrupt_pending: false,
        history: options.history,
        remembered,
        peripherals: Vec::new(),
    };
    session.refresh_status();
    if options.continue_run {
        let action = session.view.start(String::new(), Instant::now());
        session.perform(action).await?;
    }
    session.paint()?;
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Keys are drawn at once; a stream of updates at most once a frame.
    let mut painted = Instant::now();
    let mut due: Option<tokio::time::Instant> = None;
    loop {
        let mut quit = false;
        let mut now_please = false;
        tokio::select! {
            biased;
            event = input.recv() => {
                now_please = true;
                match event {
                    None => quit = true,
                    Some(Ok(event)) => {
                        let action = session.view.on_input(event, Instant::now());
                        session.remember_input();
                        if let Some(action) = action {
                            quit = session.perform(action).await?;
                        }
                    }
                    Some(Err((width, height))) => session.painter.resize(width, height),
                }
            }
            Some(update) = updates_rx.recv() => {
                if let Some(action) = session.update(update) {
                    quit = session.perform(action).await?;
                }
            }
            _ = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() => {
                now_please = true;
            }
            _ = ticker.tick(), if session.view.in_turn() => session.peripherals(),
        }
        // Everything already waiting goes into this frame.
        while let Ok(update) = updates_rx.try_recv() {
            if let Some(action) = session.update(update) {
                quit |= session.perform(action).await?;
            }
        }
        if quit || session.view.should_quit {
            break;
        }
        if now_please || painted.elapsed() >= FRAME {
            session.paint()?;
            painted = Instant::now();
            due = None;
        } else if due.is_none() {
            due = Some(tokio::time::Instant::from_std(painted + FRAME));
        }
    }
    if let Some(turn_id) = session.view.turn_id().map(str::to_string) {
        let _ = session
            .chat
            .hub
            .interrupt_turn(session.chat.thread, turn_id)
            .await;
    }
    session.paint()?;
    session.painter.finish(&mut *session.out)?;
    Ok(session.chat)
}

/// Run the chat on the process's terminal: raw mode, bracketed paste and
/// disambiguated keys while it runs, restored afterwards (also on panic).
pub async fn run_terminal(chat: Chat, options: Options) -> io::Result<Chat> {
    use starlings_tui::chat::crossterm::event::{
        DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    };
    use starlings_tui::chat::crossterm::{execute, terminal};

    fn restore() {
        let mut stdout = io::stdout();
        let _ = execute!(stdout, PopKeyboardEnhancementFlags, DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
    }

    let size = terminal::size().unwrap_or((80, 24));
    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    let _ = execute!(stdout, EnableBracketedPaste);
    let _ = execute!(
        stdout,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        previous(info);
    }));
    let (sender, receiver) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(event) = starlings_tui::chat::crossterm::event::read() {
            if let Some(event) = starlings_tui::chat::translate(event) {
                if sender.send(event).is_err() {
                    break;
                }
            }
        }
    });
    let result = run(chat, options, receiver, &mut stdout, size).await;
    restore();
    result
}
