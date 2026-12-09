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
use kernel::conversation::{ClientCapabilities, TurnImage, TurnMode};
use kernel::drivers::sound::VoiceSettings;
use kernel::AgentId;
use starlings_i18n::t;
use starlings_sdk::{ServerRequestAnswer, StopReason, TurnEvent, TurnItem};
use starlings_tui::chat::image::Protocol;
use starlings_tui::chat::{
    banner, transcript, ChatAction, ChatUpdate, ChatView, Input, Painter, SessionEntry, StatusInfo,
    StyledLine, Theme, Tone,
};
use tokio::sync::mpsc;

use crate::commands::{self, Chat, Effect};
use crate::slash::{self, work, ClientEffect};
use crate::voice_cmd::VoiceMode;

/// The shortest time between two frames of a streaming update (60 a second).
const FRAME: Duration = Duration::from_millis(16);

/// What the terminal sends: a key or paste, or a new size.
pub type TermEvent = Result<Input, (u16, u16)>;

/// What only the owner of the terminal can do for the chat.
#[derive(Default)]
pub struct Hooks {
    /// Called with `true` before another program (the editor) takes the
    /// terminal and with `false` when it is back.
    pub suspend: Option<Box<dyn FnMut(bool) + Send>>,
    /// The inline image protocol of the terminal, when it has one.
    pub images: Option<Protocol>,
}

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
    images: Vec<kernel::vision::ImageInput>,
    updates: &mpsc::UnboundedSender<ChatUpdate>,
    voice: (Arc<VoiceMode>, VoiceSettings),
) {
    let hub = hub.clone();
    let updates = updates.clone();
    tokio::spawn(async move {
        let mut turn = match hub
            .start_local_turn_images(
                thread,
                input,
                mode,
                ClientCapabilities::interactive(),
                false,
                images,
            )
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
                LocalEvent::Request(request) => match crate::session::auto_answer(&hub, &request) {
                    Some(answer) => {
                        let _ = hub.answer(thread, request.request_id.clone(), answer).await;
                        continue;
                    }
                    None => TurnEvent::Request(request),
                },
            };
            let _ = updates.send(ChatUpdate::Turn(Box::new(event)));
        }
        let error = turn
            .outcome()
            .is_none()
            .then(|| t!("the turn ended without a result").to_string());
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
    hooks: Hooks,
    /// Whether the terminal takes colours (the skin may change, this not).
    color: bool,
    /// How the turn that is running ended, once it has.
    ended: Option<work::TurnEnd>,
    /// The battery's charge and when it was read.
    battery: Option<(Option<String>, Instant)>,
    /// The agent's todo list as panel lines, read when it may have changed.
    todos: Vec<StyledLine>,
    /// The running background commands as panel lines.
    processes: Vec<StyledLine>,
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

    /// Bring the view in line with the session: display settings, the skin,
    /// the panels above the input, finished background work, a draft.
    fn sync(&mut self) {
        let session = self.chat.session.clone();
        let settings = session.settings();
        let mut display = session.display();
        if settings.battery {
            let fresh = self
                .battery
                .as_ref()
                .is_some_and(|(_, read)| read.elapsed() < Duration::from_secs(60));
            if !fresh {
                self.battery = Some((slash::host::battery(), Instant::now()));
            }
            display.battery = self.battery.as_ref().and_then(|(charge, _)| charge.clone());
        }
        if self.view.display != display {
            self.view.display = display;
        }
        let mut theme = session.theme();
        theme.color = self.color;
        self.theme = theme;
        for text in self.view.take_queued() {
            session.lock().queue.push_back(text);
        }
        let notices = session.take_notices();
        if !notices.is_empty() {
            let _ = self
                .view
                .apply(ChatUpdate::Lines(command_lines(notices)), Instant::now());
        }
        if let Some(draft) = session.take_draft() {
            let _ = self.view.apply(ChatUpdate::Draft(draft), Instant::now());
        }
        let mut panels = self.todos.clone();
        panels.extend(self.processes.iter().cloned());
        panels.extend(session.panels(Instant::now()));
        let _ = self.view.apply(ChatUpdate::Panels(panels), Instant::now());
    }

    /// A bell or a notification, when the view asks for attention.
    fn attention(&mut self) -> io::Result<()> {
        let Some(why) = self.view.take_attention() else {
            return Ok(());
        };
        let settings = self.chat.session.settings();
        if settings.bell {
            self.out.write_all(b"\x07")?;
        }
        if settings.notify {
            self.out
                .write_all(slash::host::notification(&format!("Starlings: {why}")).as_bytes())?;
        }
        self.out.flush()
    }

    /// Start the next piece of work the session has by itself (a queued
    /// prompt, the goal, a loop that is due), when nothing runs.
    async fn next_work(&mut self, ended: Option<work::TurnEnd>) -> io::Result<bool> {
        if self.view.in_turn() {
            return Ok(false);
        }
        match work::next(&self.chat.session, ended.as_ref(), Instant::now()) {
            Some(prompt) => {
                let action = self.view.start(prompt, Instant::now());
                Box::pin(self.perform(action)).await
            }
            None => Ok(false),
        }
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
        if let ChatUpdate::Turn(event) = &update {
            if let TurnEvent::Item(TurnItem::TurnCompleted {
                stop_reason,
                content,
                ..
            }) = &**event
            {
                self.ended = Some(work::TurnEnd {
                    reply: content.clone(),
                    stopped: *stop_reason != StopReason::Completed,
                });
            }
        }
        if let ChatUpdate::TurnEnded { error, .. } = &update {
            let ended = self.ended.get_or_insert_with(work::TurnEnd::default);
            ended.stopped |= error.is_some();
        }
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

    fn answer(&self, request_id: String, answer: ServerRequestAnswer) {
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

    fn steer(&self, turn_id: String, text: String) {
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

    /// Do what a command asks of the client itself. `true` to exit.
    async fn client_effect(&mut self, effect: ClientEffect) -> io::Result<bool> {
        match effect {
            ClientEffect::Redraw => self.painter.clear_screen(&mut *self.out)?,
            ClientEffect::Compose { text } => {
                let editor = slash::host::editor_command(&self.chat.session.settings().editor);
                if let Some(suspend) = self.hooks.suspend.as_mut() {
                    suspend(true);
                }
                let written = slash::host::compose(&editor, &text);
                if let Some(suspend) = self.hooks.suspend.as_mut() {
                    suspend(false);
                }
                // The editor had the screen: the live area starts again.
                self.painter.commit_raw(&mut *self.out, b"")?;
                match written {
                    Ok(written) if written.is_empty() => self
                        .view
                        .notice(t!("the message was empty; nothing was sent")),
                    Ok(written) if self.view.in_turn() => {
                        let _ = self.view.apply(ChatUpdate::Draft(written), Instant::now());
                    }
                    Ok(written) => {
                        let action = self.view.start(written, Instant::now());
                        return Box::pin(self.perform(action)).await;
                    }
                    Err(error) => {
                        let _ = self.view.apply(
                            ChatUpdate::Lines(command_lines(vec![error])),
                            Instant::now(),
                        );
                        let _ = self.view.apply(ChatUpdate::Draft(text), Instant::now());
                    }
                }
            }
            ClientEffect::Copy(text) => {
                // The terminal's own clipboard (through SSH too), and the
                // system's where a clipboard program is found.
                self.out.write_all(slash::host::osc52(&text).as_bytes())?;
                self.out.flush()?;
                let program = self.chat.session.lock().clipboard_program.clone();
                let _ = slash::host::clipboard_copy(&text, program.as_deref());
            }
            ClientEffect::Choose { title, items } => {
                let _ = self
                    .view
                    .apply(ChatUpdate::Choose { title, items }, Instant::now());
            }
            ClientEffect::Steer(text) => match self.view.turn_id().map(str::to_string) {
                Some(turn_id) => self.steer(turn_id, text),
                None if self.view.in_turn() => {
                    self.chat.session.lock().queue.push_back(text);
                }
                None => {
                    let action = self.view.start(text, Instant::now());
                    return Box::pin(self.perform(action)).await;
                }
            },
            ClientEffect::Stop => {
                if self.view.in_turn() {
                    match self.view.turn_id().map(str::to_string) {
                        Some(turn_id) => self.interrupt(turn_id),
                        None => self.interrupt_pending = true,
                    }
                }
            }
            ClientEffect::Attached { name } => {
                let attachment = self
                    .chat
                    .session
                    .lock()
                    .attachments
                    .iter()
                    .rev()
                    .find(|attachment| attachment.name == name)
                    .cloned();
                if let (Some(protocol), Some(attachment)) = (self.hooks.images, attachment) {
                    if let Some(drawn) = protocol.draw(&attachment.media_type, &attachment.bytes, 8)
                    {
                        self.painter.commit_raw(&mut *self.out, &drawn)?;
                    }
                }
            }
        }
        Ok(false)
    }

    /// Apply a command's effect. `true` to exit.
    async fn effect(&mut self, effect: Effect) -> bool {
        match effect {
            Effect::None => {}
            Effect::Exit => return true,
            Effect::Client(effect) => {
                return self.client_effect(effect).await.unwrap_or(false);
            }
            Effect::Turn(input) if self.view.in_turn() => {
                // A turn is running: this one goes after it.
                self.chat.session.lock().queue.push_back(input);
            }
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
                            t!("── new conversation {id} ──", id = &thread[..8]),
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
            ChatAction::Submit(input) => {
                self.ended = None;
                // What `!command`s printed, `@references` and attached
                // images go with the message.
                let (input, attached, notes) = slash::prepare(&self.chat, &input).await;
                let mut notes: Vec<String> =
                    notes.into_iter().map(|note| format!("  {note}")).collect();
                let images: Vec<TurnImage> = attached
                    .iter()
                    .map(|image| TurnImage::from_bytes(image.media_type.clone(), &image.bytes))
                    .collect();
                let images = match kernel::conversation::turn_images(&images) {
                    Ok(images) => images,
                    Err(error) => {
                        notes.push(format!(
                            "  {}",
                            t!("images were not sent: {error}", error = error.message)
                        ));
                        Vec::new()
                    }
                };
                if !images.is_empty() {
                    notes.push(format!(
                        "  {}",
                        t!("with {count} image(s)", count = images.len())
                    ));
                }
                if !notes.is_empty() {
                    let _ = self
                        .view
                        .apply(ChatUpdate::Lines(command_lines(notes)), Instant::now());
                }
                start_turn(
                    &self.chat.hub,
                    self.chat.thread,
                    input,
                    self.mode,
                    images,
                    &self.updates,
                    (Arc::clone(&self.chat.voice), self.chat.config.voice.clone()),
                )
            }
            ChatAction::Steer { turn_id, text } => self.steer(turn_id, text),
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
            ChatAction::Answer { request_id, answer } => self.answer(request_id, answer),
            ChatAction::AnswerAlways {
                request_id,
                tool,
                digest,
            } => {
                let kept = slash::remember_always(
                    &self.chat.hub,
                    &self.chat.session,
                    self.chat.workspace.as_deref(),
                    &tool,
                    &digest,
                );
                let _ = self
                    .view
                    .apply(ChatUpdate::Lines(command_lines(vec![kept])), Instant::now());
                self.answer(request_id, ServerRequestAnswer::Approve);
            }
            ChatAction::Command(line) => {
                let name = line.split_whitespace().next().unwrap_or("").to_string();
                let name = starlings_tui::chat::truncate(&name, 24);
                if self.view.in_turn() && commands::needs_idle(&name) {
                    self.view.notice(t!(
                        "{name} waits until the turn ends (Esc interrupts it)",
                        name = name
                    ));
                    return Ok(false);
                }
                self.view.notice(format!("{name}…"));
                self.paint()?;
                // Words heard while a voice command records are shown as
                // they come.
                let (heard, mut partials) = mpsc::unbounded_channel();
                let voice = Arc::clone(&self.chat.voice);
                voice.show_partials_in(Some(heard));
                let outcome = {
                    let run = self.chat.run(&line);
                    tokio::pin!(run);
                    loop {
                        tokio::select! {
                            outcome = &mut run => break outcome,
                            Some(text) = partials.recv() => {
                                self.view.notice(format!("Heard: {text}"));
                                let frame = self.view.frame(self.painter.width(), Instant::now());
                                self.painter.paint(&mut *self.out, &self.theme, &frame)?;
                            }
                        }
                    }
                };
                voice.show_partials_in(None);
                self.view.notice(String::new());
                if let Some(outcome) = outcome {
                    let _ = self.view.apply(
                        ChatUpdate::Lines(command_lines(outcome.lines)),
                        Instant::now(),
                    );
                    if Box::pin(self.effect(outcome.effect)).await {
                        return Ok(true);
                    }
                }
                self.refresh_status();
                self.todos = work::todo_panel(&self.chat);
                self.sync();
                // A command may have queued work (`/queue`, `/loop`).
                return Box::pin(self.next_work(None)).await;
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
                Box::pin(self.effect(outcome.effect)).await;
                self.refresh_status();
                self.todos = work::todo_panel(&self.chat);
                self.sync();
            }
            ChatAction::ClearScreen => self.painter.clear_screen(&mut *self.out)?,
            ChatAction::Quit => return Ok(true),
        }
        Ok(false)
    }

    /// Fold in an update and go on with what follows from it: a queued
    /// message, or the session's own next piece of work when a turn ended.
    /// `Ok(true)` to exit.
    async fn fold(&mut self, update: ChatUpdate) -> io::Result<bool> {
        let ended = matches!(update, ChatUpdate::TurnEnded { .. });
        let todo = match &update {
            ChatUpdate::Turn(event) => matches!(
                &**event,
                TurnEvent::Item(TurnItem::ToolCallCompleted { name, .. }) if name.starts_with("todo_")
            ),
            ChatUpdate::TurnEnded { .. } | ChatUpdate::Reset { .. } => true,
            _ => false,
        };
        let next = self.update(update);
        if todo {
            self.todos = work::todo_panel(&self.chat);
        }
        self.sync();
        if let Some(action) = next {
            return self.perform(action).await;
        }
        if ended {
            let how = self.ended.take();
            let quit = self.next_work(Some(how.unwrap_or_default())).await?;
            self.sync();
            return Ok(quit);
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
    input: mpsc::UnboundedReceiver<TermEvent>,
    out: &mut W,
    size: (u16, u16),
) -> io::Result<Chat> {
    run_with(chat, options, Hooks::default(), input, out, size).await
}

/// [`run`], with what the owner of the terminal can do for the chat.
pub async fn run_with<W: Write>(
    chat: Chat,
    options: Options,
    hooks: Hooks,
    mut input: mpsc::UnboundedReceiver<TermEvent>,
    out: &mut W,
    size: (u16, u16),
) -> io::Result<Chat> {
    let (updates, mut updates_rx) = mpsc::unbounded_channel();
    let mut view = ChatView::new(chat.thread.to_string(), slash::catalog());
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
        .unwrap_or_else(|| t!("managed").into());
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
        hooks,
        color: options.theme.color,
        ended: None,
        battery: None,
        todos: Vec::new(),
        processes: Vec::new(),
    };
    session.todos = work::todo_panel(&session.chat);
    let started = slash::startup(&session.chat).await;
    if !started.is_empty() {
        let _ = session
            .view
            .apply(ChatUpdate::Lines(command_lines(started)), Instant::now());
    }
    session.sync();
    session.refresh_status();
    if options.continue_run {
        let action = session.view.start(String::new(), Instant::now());
        session.perform(action).await?;
    }
    session.paint()?;
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Work that goes on by itself: loops that come due, background runs
    // that end, the panels' clocks.
    let mut work_ticker = tokio::time::interval(Duration::from_millis(500));
    work_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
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
                        session.sync();
                    }
                    Some(Err((width, height))) => session.painter.resize(width, height),
                }
            }
            Some(update) = updates_rx.recv() => {
                quit = session.fold(update).await?;
            }
            _ = work_ticker.tick() => {
                let before = session.view.panels().to_vec();
                session.processes = slash::overlays::process_panel(&session.chat).await;
                session.sync();
                quit = session.next_work(None).await?;
                now_please = before != session.view.panels();
            }
            _ = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() => {
                now_please = true;
            }
            _ = ticker.tick(), if session.view.in_turn() => session.peripherals(),
        }
        // Everything already waiting goes into this frame.
        while let Ok(update) = updates_rx.try_recv() {
            quit |= session.fold(update).await?;
        }
        session.attention()?;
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
/// disambiguated keys while it runs, restored afterwards (also on panic)
/// and while the editor has the terminal.
pub async fn run_terminal(chat: Chat, options: Options) -> io::Result<Chat> {
    use starlings_tui::chat::crossterm::event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    };
    use starlings_tui::chat::crossterm::{execute, terminal};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn restore(mouse: bool) {
        let mut stdout = io::stdout();
        if mouse {
            let _ = execute!(stdout, DisableMouseCapture);
        }
        let _ = execute!(stdout, PopKeyboardEnhancementFlags, DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
    }

    fn enter(mouse: bool) -> io::Result<()> {
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        let _ = execute!(stdout, EnableBracketedPaste);
        let _ = execute!(
            stdout,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
        if mouse {
            let _ = execute!(stdout, EnableMouseCapture);
        }
        Ok(())
    }

    let settings = chat.session.settings();
    let mouse = settings.mouse;
    let size = terminal::size().unwrap_or((80, 24));
    enter(mouse)?;
    let mut stdout = io::stdout();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore(mouse);
        previous(info);
    }));
    // The reader leaves the terminal's input alone while the editor runs.
    let paused = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::unbounded_channel();
    {
        let paused = Arc::clone(&paused);
        std::thread::spawn(move || loop {
            if paused.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }
            match starlings_tui::chat::crossterm::event::poll(Duration::from_millis(50)) {
                Ok(false) => continue,
                Ok(true) if paused.load(Ordering::SeqCst) => continue,
                Ok(true) => {}
                Err(_) => break,
            }
            let Ok(event) = starlings_tui::chat::crossterm::event::read() else {
                break;
            };
            if let Some(event) = starlings_tui::chat::translate(event) {
                if sender.send(event).is_err() {
                    break;
                }
            }
        });
    }
    let hooks = Hooks {
        suspend: Some(Box::new(move |away| {
            if away {
                paused.store(true, Ordering::SeqCst);
                // Let a poll in flight end before the editor reads keys.
                std::thread::sleep(Duration::from_millis(60));
                restore(mouse);
            } else {
                let _ = enter(mouse);
                paused.store(false, Ordering::SeqCst);
            }
        })),
        images: Protocol::choose(&settings.inline_images, |name| std::env::var(name).ok()),
    };
    let result = run_with(chat, options, hooks, receiver, &mut stdout, size).await;
    restore(mouse);
    result
}
