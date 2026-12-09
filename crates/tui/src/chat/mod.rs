//! The interactive chat client: one conversation thread in the terminal.
//!
//! Output is inline: finished lines (your messages, the agent's text as each
//! line completes, tool results) are committed once above a small live area
//! and then belong to the terminal's scrollback, so they can be scrolled,
//! searched and copied like any other output. The live area holds what is
//! still changing: the line being streamed, running tools, a pending
//! approval or question, the input and the status line.
//!
//! [`ChatView`] is render-free: the event loop feeds it [`Input`] and
//! [`ChatUpdate`]s, performs the [`ChatAction`]s it returns, and paints the
//! [`render::Frame`] it produces with a [`render::Painter`].

pub mod editor;
pub mod image;
pub mod render;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use starlings_i18n::t;
use starlings_sdk::{
    ServerRequest, ServerRequestAnswer, ServerRequestBody, StopReason, TurnEvent, TurnItem,
    TurnUsage,
};
use unicode_width::UnicodeWidthStr;

pub use crate::conversation::suggested_rule;
use crate::conversation::{compaction_note, report_lines, session_rule_label, stop_name};
pub use editor::Editor;
pub use ratatui::crossterm;
pub use render::{
    sanitize, sanitize_lines, Cursor, Frame, Markdown, Painter, Span, StyledLine, Theme, Tone,
    SKINS,
};

/// A key or a paste, as the chat sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Paste(String),
}

/// A key with its modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Key {
    pub fn plain(code: KeyCode) -> Self {
        Self {
            code,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    pub fn ctrl(character: char) -> Self {
        Self {
            ctrl: true,
            ..Self::plain(KeyCode::Char(character))
        }
    }

    pub fn alt(code: KeyCode) -> Self {
        Self {
            alt: true,
            ..Self::plain(code)
        }
    }

    /// `ctrl+CHAR`, `alt+CHAR` or `f1`..`f12`, as a setting names a key.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_lowercase();
        let one = |rest: &str| {
            let mut chars = rest.chars();
            match (chars.next(), chars.next()) {
                (Some(character), None) if character.is_ascii_alphanumeric() => Some(character),
                _ => None,
            }
        };
        if let Some(rest) = text.strip_prefix("ctrl+") {
            return one(rest).map(Self::ctrl);
        }
        if let Some(rest) = text.strip_prefix("alt+") {
            return one(rest).map(|character| Self::alt(KeyCode::Char(character)));
        }
        let number: u8 = text.strip_prefix('f')?.parse().ok()?;
        (1..=12)
            .contains(&number)
            .then(|| Self::plain(KeyCode::F(number)))
    }
}

impl From<KeyEvent> for Key {
    fn from(event: KeyEvent) -> Self {
        Self {
            code: event.code,
            ctrl: event.modifiers.contains(KeyModifiers::CONTROL),
            alt: event.modifiers.contains(KeyModifiers::ALT),
            shift: event.modifiers.contains(KeyModifiers::SHIFT),
        }
    }
}

/// What a terminal event means to the chat; `None` for events it ignores.
/// A resize is returned as `Err((width, height))`.
pub fn translate(event: Event) -> Option<Result<Input, (u16, u16)>> {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => Some(Ok(Input::Key(key.into()))),
        Event::Paste(text) => Some(Ok(Input::Paste(text))),
        // The wheel (with mouse reporting on) moves like the arrow keys.
        Event::Mouse(mouse) => match mouse.kind {
            MouseEventKind::ScrollUp => Some(Ok(Input::Key(Key::plain(KeyCode::Up)))),
            MouseEventKind::ScrollDown => Some(Ok(Input::Key(Key::plain(KeyCode::Down)))),
            _ => None,
        },
        Event::Resize(width, height) => Some(Err((width, height))),
        _ => None,
    }
}

/// The input as a sequence of keys: each character typed, `\n` as Enter.
pub fn keys(text: &str) -> Vec<Input> {
    text.chars()
        .map(|character| {
            Input::Key(Key::plain(match character {
                '\n' => KeyCode::Enter,
                character => KeyCode::Char(character),
            }))
        })
        .collect()
}

/// What the status line shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatusInfo {
    pub model: String,
    /// Tokens of this conversation.
    pub tokens: u64,
    /// Cost of this conversation in USD, and whether it is an estimate.
    pub cost: Option<(f64, bool)>,
    /// Prompt tokens of the latest request and the model's context window
    /// (0 when the window is not known).
    pub context: Option<(u32, u32)>,
    pub orchestrated: bool,
    pub dry_run: bool,
}

/// A saved conversation, for the resume picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    pub thread_id: String,
    pub title: String,
    pub when: String,
    pub current: bool,
}

/// What choosing an entry of a picker does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceRun {
    /// Switch to this saved conversation.
    Resume(String),
    /// Run this command line.
    Command(String),
    /// Put this text in the input, to edit and send.
    Draft(String),
}

/// An entry of a picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub detail: String,
    /// Also matched by the filter, from its start (an id).
    pub key: String,
    pub run: ChoiceRun,
}

impl Choice {
    /// An entry that runs `command`.
    pub fn command(
        label: impl Into<String>,
        detail: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            key: String::new(),
            run: ChoiceRun::Command(command.into()),
        }
    }
}

/// How much of the tools' work is shown (`/verbose`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Verbosity {
    /// Nothing of the tool calls.
    Off,
    /// A call's line only when the tool differs from the one before.
    New,
    /// Every call with the first lines of its result.
    #[default]
    All,
    /// Every call with its whole arguments and more of its result.
    Verbose,
}

/// How the model's reasoning is shown (`/reasoning show|hide|full`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReasoningView {
    Hide,
    /// Its first line.
    #[default]
    Summary,
    Full,
}

/// What a message typed while the agent works does (`/busy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Busy {
    /// It waits for the turn to end.
    Queue,
    /// It joins the running turn.
    #[default]
    Steer,
    /// It stops the turn and goes next.
    Interrupt,
}

macro_rules! named {
    ($type:ident { $($variant:ident => $name:literal),+ $(,)? }) => {
        impl $type {
            pub const NAMES: &'static [&'static str] = &[$($name),+];

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name),+
                }
            }

            pub fn parse(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

named!(Verbosity { Off => "off", New => "new", All => "all", Verbose => "verbose" });
named!(ReasoningView { Hide => "hide", Summary => "summary", Full => "full" });
named!(Busy { Queue => "queue", Steer => "steer", Interrupt => "interrupt" });

/// How the chat shows things: what the display commands change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    /// `[HH:MM]` before each message.
    pub timestamps: bool,
    /// The status line under the input.
    pub statusbar: bool,
    pub verbosity: Verbosity,
    pub reasoning: ReasoningView,
    pub busy: Busy,
    /// The battery's charge, for the status line.
    pub battery: Option<String>,
    /// A mascot for the status line: its faces, resting then working.
    pub pet: Option<(String, String)>,
    /// Ask for attention (a bell, a notification) when a turn ends or
    /// waits for an answer.
    pub attention: bool,
    /// The push-to-talk key: it runs `/voice`, which records a message.
    pub push_to_talk: Option<Key>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            timestamps: false,
            statusbar: true,
            verbosity: Verbosity::default(),
            reasoning: ReasoningView::default(),
            busy: Busy::default(),
            battery: None,
            pet: None,
            attention: false,
            push_to_talk: None,
        }
    }
}

/// I/O for the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatAction {
    /// Start a turn with this input.
    Submit(String),
    /// Add a message to the running turn.
    Steer {
        turn_id: String,
        text: String,
    },
    /// Stop the running turn.
    Interrupt {
        turn_id: Option<String>,
    },
    /// Answer the pending request.
    Answer {
        request_id: String,
        answer: ServerRequestAnswer,
    },
    /// Approve the pending tool call once, and keep an exact rule for it:
    /// a later call of the same tool with the same arguments, in the same
    /// workspace, is approved without asking.
    AnswerAlways {
        request_id: String,
        tool: String,
        /// The digest of the call's arguments: what the kept rule matches.
        digest: String,
    },
    /// A command for the event loop, as typed (`/name …` or `!shell`).
    Command(String),
    /// Switch to this saved conversation.
    Resume(String),
    /// Clear the screen.
    ClearScreen,
    Quit,
}

/// What the event loop reports back.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatUpdate {
    /// The turn the last [`ChatAction::Submit`] asked for was opened.
    TurnOpened {
        turn_id: String,
    },
    /// An item or server request of the turn.
    Turn(Box<TurnEvent>),
    /// The turn's stream ended; `error` when it could not run or broke,
    /// `cost` what it cost (USD, and whether that is an estimate).
    TurnEnded {
        error: Option<String>,
        cost: Option<(f64, bool)>,
    },
    /// The running turn did not take a steering message.
    SteerRefused(String),
    /// An answer was refused; the request stays open.
    AnswerRefused(String),
    /// Lines to show (a command's output).
    Lines(Vec<StyledLine>),
    /// A short message for the status line.
    Notice(String),
    Status(StatusInfo),
    /// Open the resume picker on these conversations.
    Sessions(Vec<SessionEntry>),
    /// Open a picker on these entries.
    Choose {
        title: String,
        items: Vec<Choice>,
    },
    /// Lines above the input while they hold: the goal, a loop, the todo
    /// list, queued messages, background work, attachments.
    Panels(Vec<StyledLine>),
    Display(Display),
    /// Put this text in the input.
    Draft(String),
    /// Now on another thread: forget the turn state and show `lines`.
    Reset {
        thread_id: String,
        lines: Vec<StyledLine>,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct RunningTool {
    call_id: String,
    name: String,
    arguments: String,
    started: Instant,
}

#[derive(Debug, Clone, PartialEq)]
struct Turn {
    id: Option<String>,
    started: Instant,
    tools: Vec<RunningTool>,
    interrupting: bool,
    completed: bool,
    shown_text: bool,
    /// How the turn ended, for its footer once its cost is known.
    footer: Option<(StopReason, TurnUsage, Duration)>,
}

#[derive(Debug, Clone, PartialEq)]
struct Picker {
    title: String,
    items: Vec<Choice>,
    selected: usize,
    filter: String,
}

impl Picker {
    fn visible(&self) -> Vec<&Choice> {
        let filter = self.filter.to_lowercase();
        self.items
            .iter()
            .filter(|item| {
                filter.is_empty()
                    || item.label.to_lowercase().contains(&filter)
                    || (!item.key.is_empty() && item.key.starts_with(&filter))
            })
            .collect()
    }

    fn choose(&self, index: usize) -> Option<ChoiceRun> {
        self.visible().get(index).map(|item| item.run.clone())
    }
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// Lines of a tool result shown under the call.
const RESULT_LINES: usize = 4;
/// A second Ctrl+C within this long of the first exits.
const EXIT_WINDOW: Duration = Duration::from_secs(2);
/// A second Esc within this long of the first opens the rewind browser.
const DOUBLE_ESCAPE: Duration = Duration::from_millis(600);
/// Lines of a tool result shown under the call when `/verbose verbose`.
const VERBOSE_RESULT_LINES: usize = 20;

/// The chat's state.
#[derive(Debug)]
pub struct ChatView {
    pub thread_id: String,
    pub status: StatusInfo,
    pub editor: Editor,
    commands: &'static [(&'static str, &'static str)],
    commit: Vec<StyledLine>,
    /// The agent text not yet ended by a newline.
    partial: String,
    markdown: Markdown,
    /// The next agent line starts a message (gets the marker).
    message_start: bool,
    /// Deltas were shown for the current message.
    streamed: bool,
    turn: Option<Turn>,
    pending: Option<ServerRequest>,
    answering: bool,
    typing_changes: bool,
    queued: VecDeque<String>,
    picker: Option<Picker>,
    notice: Option<String>,
    exit_armed: Option<Instant>,
    escaped: Option<Instant>,
    pub should_quit: bool,
    pub display: Display,
    panels: Vec<StyledLine>,
    /// The tool of the last call line shown, for [`Verbosity::New`].
    last_tool: Option<String>,
    /// Why the person should look now, until the event loop takes it.
    attention: Option<String>,
    /// The time of day for timestamps.
    pub clock: fn() -> String,
}

/// Up to `max` display columns of `text`, with `…` when cut.
pub fn truncate(text: &str, max: usize) -> String {
    if text.width() <= max {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let size = unicode_width::UnicodeWidthChar::width(character).unwrap_or(0);
        if used + size + 1 > max {
            break;
        }
        out.push(character);
        used += size;
    }
    out.push('…');
    out
}

/// A tool call's arguments in a few words: the command, path or query when
/// there is one, otherwise `key=value` pairs.
pub fn summarize_arguments(arguments: &str) -> String {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(arguments)
    else {
        return arguments.split_whitespace().collect::<Vec<_>>().join(" ");
    };
    let text = |value: &serde_json::Value| match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_string)
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => other.to_string(),
    };
    if let Some(command) = map.get("command") {
        let mut line = text(command);
        if let Some(args) = map.get("args") {
            line.push(' ');
            line.push_str(&text(args));
        }
        return line.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    for key in [
        "path",
        "file_path",
        "pattern",
        "query",
        "url",
        "name",
        "question",
        "key",
    ] {
        if let Some(value) = map.get(key) {
            return text(value).split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    map.iter()
        .map(|(key, value)| format!("{key}={}", text(value)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A tool result preview made readable: the text of a JSON result's main
/// field (`content`, `stdout`, `output`, …), a list one item a line, else
/// the preview as it is. Previews are cut at a few hundred characters, so a
/// cut-off JSON object still shows the start of its text.
pub fn readable_result(preview: &str) -> String {
    use serde_json::Value;
    const FIELDS: [&str; 7] = [
        "content", "stdout", "output", "text", "result", "message", "error",
    ];
    let trimmed = preview.trim();
    let item = |value: &Value| match value {
        Value::String(text) => text.clone(),
        Value::Object(map) => ["name", "path", "id"]
            .iter()
            .find_map(|key| map.get(*key).and_then(Value::as_str))
            .map_or_else(|| value.to_string(), str::to_string),
        other => other.to_string(),
    };
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::String(text)) => return text,
        Ok(Value::Array(items)) => return items.iter().map(item).collect::<Vec<_>>().join("\n"),
        Ok(Value::Object(map)) => {
            for key in FIELDS {
                if let Some(Value::String(text)) = map.get(key) {
                    let mut text = text.clone();
                    if let Some(Value::String(stderr)) =
                        map.get("stderr").filter(|_| key == "stdout")
                    {
                        if !stderr.trim().is_empty() {
                            text = format!("{text}\n{stderr}");
                        }
                    }
                    if text.trim().is_empty() {
                        if let Some(code) = map.get("exit_code") {
                            return t!("exit code {code}", code = code);
                        }
                    }
                    return text;
                }
            }
            if let Some(Value::Array(items)) = map.values().find(|value| value.is_array()) {
                return items.iter().map(item).collect::<Vec<_>>().join("\n");
            }
            return map
                .iter()
                .map(|(key, value)| format!("{key}: {}", item(value)))
                .collect::<Vec<_>>()
                .join("\n");
        }
        Ok(_) => return trimmed.to_string(),
        Err(_) => {}
    }
    for key in FIELDS {
        let Some(start) = trimmed.find(&format!("\"{key}\":\"")) else {
            continue;
        };
        let mut text = String::new();
        let mut characters = trimmed[start + key.len() + 4..].chars();
        let mut closed = false;
        while let Some(character) = characters.next() {
            match character {
                '"' => {
                    closed = true;
                    break;
                }
                '\\' => match characters.next() {
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    Some('r') => {}
                    Some(other) => text.push(other),
                    None => break,
                },
                other => text.push(other),
            }
        }
        if !closed {
            text.push('…');
        }
        return text;
    }
    trimmed.to_string()
}

/// `text` indented and padded to `width` columns, with at least two spaces
/// before what follows.
pub fn column(text: &str, width: usize) -> String {
    format!(
        "  {text}{}",
        " ".repeat(width.saturating_sub(text.width()).max(2))
    )
}

/// Tokens as `1.2k`.
pub fn compact_number(value: u64) -> String {
    match value {
        0..1_000 => value.to_string(),
        1_000..1_000_000 => format!("{:.1}k", value as f64 / 1_000.0),
        _ => format!("{:.1}M", value as f64 / 1_000_000.0),
    }
}

/// Dollars: four decimals under a cent.
pub fn dollars(value: f64) -> String {
    if value > 0.0 && value < 0.01 {
        format!("${value:.4}")
    } else {
        format!("${value:.2}")
    }
}

impl ChatView {
    pub fn new(
        thread_id: impl Into<String>,
        commands: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            thread_id: thread_id.into(),
            status: StatusInfo::default(),
            editor: Editor::default(),
            commands,
            commit: Vec::new(),
            partial: String::new(),
            markdown: Markdown::default(),
            message_start: true,
            streamed: false,
            turn: None,
            pending: None,
            answering: false,
            typing_changes: false,
            queued: VecDeque::new(),
            picker: None,
            notice: None,
            exit_armed: None,
            escaped: None,
            should_quit: false,
            display: Display::default(),
            panels: Vec::new(),
            last_tool: None,
            attention: None,
            clock,
        }
    }

    /// Messages waiting for the turn to end, taken by the event loop, which
    /// keeps the queue (`/queue`).
    pub fn take_queued(&mut self) -> Vec<String> {
        self.queued.drain(..).collect()
    }

    /// Why the person should look now (a turn ended, a request waits),
    /// once, when [`Display::attention`] is on.
    pub fn take_attention(&mut self) -> Option<String> {
        self.attention.take()
    }

    fn attend(&mut self, why: impl Into<String>) {
        if self.display.attention {
            self.attention = Some(why.into());
        }
    }

    /// `[HH:MM] ` when timestamps are on.
    fn stamp(&self) -> Option<String> {
        self.display
            .timestamps
            .then(|| format!("[{}] ", (self.clock)()))
    }

    /// The lines shown above the input ([`ChatUpdate::Panels`]).
    pub fn panels(&self) -> &[StyledLine] {
        &self.panels
    }

    /// Whether a picker is open.
    pub fn picking(&self) -> bool {
        self.picker.is_some()
    }

    pub fn in_turn(&self) -> bool {
        self.turn.is_some()
    }

    /// The running turn's id, once it is known.
    pub fn turn_id(&self) -> Option<&str> {
        self.turn.as_ref().and_then(|turn| turn.id.as_deref())
    }

    /// Messages waiting for the running turn to end.
    pub fn queued(&self) -> impl Iterator<Item = &String> {
        self.queued.iter()
    }

    /// Show `line` above the live area.
    pub fn commit(&mut self, line: StyledLine) {
        self.commit.push(line);
    }

    /// A short message for the status line; an empty one clears it.
    pub fn notice(&mut self, text: impl Into<String>) {
        self.notice = Some(text.into()).filter(|text| !text.is_empty());
    }

    fn note(&mut self, text: impl Into<String>, tone: Tone) {
        self.commit(
            StyledLine::new()
                .push("  ", Tone::Plain)
                .push(text, tone)
                .hang(4),
        );
    }

    // ---- agent text ----

    fn agent_line(&mut self, raw: &str) {
        let first = std::mem::replace(&mut self.message_start, false);
        if let Some(line) = self.markdown.line(raw, first) {
            if first {
                self.commit(StyledLine::new());
                if let Some(stamp) = self.stamp() {
                    self.commit(StyledLine::toned(stamp, Tone::Dim));
                }
            }
            self.commit(line);
        } else if first {
            self.message_start = true;
        }
        if let Some(turn) = &mut self.turn {
            turn.shown_text = true;
        }
    }

    fn push_text(&mut self, delta: &str) {
        self.partial.push_str(delta);
        while let Some(end) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=end).collect();
            self.agent_line(line.trim_end_matches(['\n', '\r']));
        }
    }

    /// End the current agent message: its last partial line is committed.
    fn end_message(&mut self) {
        if !self.partial.is_empty() {
            let line = std::mem::take(&mut self.partial);
            self.agent_line(&line);
        }
        self.markdown = Markdown::default();
        self.message_start = true;
        self.streamed = false;
    }

    fn show_message(&mut self, content: &str) {
        for line in content.trim_end().lines() {
            self.agent_line(line);
        }
        self.end_message();
    }

    // ---- updates ----

    /// Fold in what the event loop reports. `Some` is a turn to start next
    /// (a message queued while the last one ran).
    pub fn apply(&mut self, update: ChatUpdate, now: Instant) -> Option<ChatAction> {
        match update {
            ChatUpdate::TurnOpened { turn_id } => {
                if let Some(turn) = &mut self.turn {
                    turn.id = Some(turn_id);
                }
            }
            ChatUpdate::Turn(event) => self.apply_event(*event, now),
            ChatUpdate::TurnEnded { error, cost } => {
                self.end_message();
                if let Some((stop, usage, elapsed)) =
                    self.turn.as_mut().and_then(|turn| turn.footer.take())
                {
                    self.footer(stop, &usage, elapsed, cost);
                }
                if let Some(error) = error {
                    self.note(format!("✗ {error}"), Tone::Error);
                }
                self.attend(t!("the turn ended"));
                self.last_tool = None;
                self.turn = None;
                self.pending = None;
                self.answering = false;
                self.typing_changes = false;
                if let Some(next) = self.queued.pop_front() {
                    return Some(self.submit(next, now));
                }
            }
            ChatUpdate::SteerRefused(text) => {
                self.queued.push_front(text);
                self.notice(t!(
                    "the turn did not take it; it is queued for after this turn"
                ));
            }
            ChatUpdate::AnswerRefused(error) => {
                self.answering = false;
                self.notice(t!("refused: {error}", error = error));
            }
            ChatUpdate::Lines(lines) => self.commit.extend(lines),
            ChatUpdate::Notice(text) => self.notice(text),
            ChatUpdate::Status(status) => self.status = status,
            ChatUpdate::Sessions(items) => {
                if items.is_empty() {
                    self.notice(t!("no saved conversations"));
                } else {
                    self.picker = Some(Picker {
                        title: t!("Resume a conversation").into(),
                        items: items
                            .into_iter()
                            .map(|item| Choice {
                                detail: format!(
                                    "{} · {}{}",
                                    item.when,
                                    item.thread_id.get(..8).unwrap_or(&item.thread_id),
                                    if item.current {
                                        format!(" · {}", t!("current"))
                                    } else {
                                        String::new()
                                    }
                                ),
                                label: item.title,
                                run: ChoiceRun::Resume(item.thread_id.clone()),
                                key: item.thread_id,
                            })
                            .collect(),
                        selected: 0,
                        filter: String::new(),
                    });
                }
            }
            ChatUpdate::Choose { title, items } => {
                if items.is_empty() {
                    self.notice(t!("nothing to choose from"));
                } else {
                    self.picker = Some(Picker {
                        title,
                        items,
                        selected: 0,
                        filter: String::new(),
                    });
                }
            }
            ChatUpdate::Panels(panels) => self.panels = panels,
            ChatUpdate::Display(display) => self.display = display,
            ChatUpdate::Draft(text) => self.editor.set(text),
            ChatUpdate::Reset { thread_id, lines } => {
                self.end_message();
                self.thread_id = thread_id;
                self.turn = None;
                self.pending = None;
                self.answering = false;
                self.typing_changes = false;
                self.queued.clear();
                self.picker = None;
                self.commit.extend(lines);
            }
        }
        None
    }

    fn apply_event(&mut self, event: TurnEvent, now: Instant) {
        let item = match event {
            TurnEvent::Request(request) => {
                self.end_message();
                self.request(request);
                return;
            }
            TurnEvent::Item(item) => item,
        };
        match item {
            TurnItem::TurnStarted { .. } => {}
            TurnItem::AgentMessageDelta { delta } => {
                self.streamed = true;
                self.push_text(&delta);
            }
            TurnItem::AgentMessage { content } => {
                if self.streamed {
                    self.end_message();
                } else {
                    self.show_message(&content);
                }
            }
            TurnItem::Reasoning { text } => {
                let mut lines = text.lines().filter(|line| !line.trim().is_empty());
                match self.display.reasoning {
                    ReasoningView::Hide => {}
                    ReasoningView::Summary => {
                        if let Some(first) = lines.next() {
                            self.note(format!("∴ {}", truncate(first.trim(), 120)), Tone::Italic);
                        }
                    }
                    ReasoningView::Full => {
                        for (index, line) in lines.enumerate() {
                            self.note(
                                format!("{} {}", if index == 0 { "∴" } else { " " }, line.trim_end()),
                                Tone::Italic,
                            );
                        }
                    }
                }
            }
            TurnItem::ToolCallStarted {
                call_id,
                name,
                arguments,
                ..
            } => {
                self.end_message();
                if let Some(turn) = &mut self.turn {
                    if !turn.tools.iter().any(|tool| tool.call_id == call_id) {
                        turn.tools.push(RunningTool {
                            call_id,
                            name,
                            arguments: summarize_arguments(&arguments),
                            started: now,
                        });
                    }
                }
            }
            TurnItem::ToolCallCompleted {
                call_id,
                name,
                decision,
                reason,
                duration_ms,
                result_preview,
                error,
                ..
            } => {
                let arguments = self
                    .turn
                    .as_mut()
                    .and_then(|turn| {
                        let index = turn.tools.iter().position(|tool| tool.call_id == call_id)?;
                        Some(turn.tools.remove(index).arguments)
                    })
                    .unwrap_or_default();
                self.tool_done(&name, &arguments, &decision, reason, duration_ms, &result_preview, error);
            }
            TurnItem::ContextPressure {
                active_tokens,
                budget_tokens,
                evicted_messages,
                ..
            } => self.note(
                format!(
                    "· {}",
                    t!(
                        "context pressure: {active} of {budget} tokens, {evicted} older message(s) paged out",
                        active = compact_number(u64::from(active_tokens)),
                        budget = compact_number(u64::from(budget_tokens)),
                        evicted = evicted_messages
                    )
                ),
                Tone::Dim,
            ),
            TurnItem::ContextCompacted {
                outcome,
                messages,
                untrusted,
                fallback_reason,
                ..
            } => self.note(
                format!(
                    "· {}",
                    compaction_note(&outcome, messages, untrusted, fallback_reason.as_deref())
                ),
                Tone::Dim,
            ),
            TurnItem::SteeringApplied { message } => {
                self.note(
                    format!(
                        "↳ {}",
                        t!("the agent took: {message}", message = truncate(&message, 100))
                    ),
                    Tone::Dim,
                )
            }
            TurnItem::ServerRequest { request } => {
                self.end_message();
                self.request(request);
            }
            TurnItem::ServerRequestResolved {
                request_id,
                resolution,
            } => {
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.request_id == request_id)
                {
                    self.pending = None;
                    self.answering = false;
                    self.typing_changes = false;
                    let tone = match resolution.as_str() {
                        "approved" | "answered" => Tone::Ok,
                        "denied" | "rejected" | "timed_out" => Tone::Error,
                        _ => Tone::Dim,
                    };
                    self.note(format!("  → {}", resolution.replace('_', " ")), tone);
                }
            }
            TurnItem::ModeChosen { mode, reason } => {
                self.note(
                    format!(
                        "· {}",
                        t!("mode: {mode} — {reason}", mode = mode, reason = reason)
                    ),
                    Tone::Dim,
                )
            }
            TurnItem::PhaseChanged { to, .. } => self.note(format!("· {to}"), Tone::Dim),
            TurnItem::BriefUpdated { file, version, .. }
            | TurnItem::FileUpdated { file, version, .. } => {
                self.note(
                    format!(
                        "· {}",
                        t!(
                            "{file} updated (version {version})",
                            file = file,
                            version = version
                        )
                    ),
                    Tone::Dim,
                )
            }
            TurnItem::PlanUpdated { version, .. } => {
                self.note(
                    format!(
                        "· {}",
                        t!("plan updated (version {version})", version = version)
                    ),
                    Tone::Dim,
                )
            }
            TurnItem::SubagentStarted {
                step_id,
                role,
                read_only,
                ..
            } => self.note(
                format!(
                    "↳ {}",
                    t!(
                        "{role} started on step {step_id} ({access})",
                        role = role,
                        step_id = step_id,
                        access = if read_only {
                            t!("read-only")
                        } else {
                            t!("may change state")
                        }
                    )
                ),
                Tone::Dim,
            ),
            TurnItem::SubagentFinished {
                step_id,
                role,
                status,
                summary,
                ..
            } => self.note(
                format!(
                    "↳ {}",
                    t!(
                        "{role} on step {step_id}: {status}{summary}",
                        role = role,
                        step_id = step_id,
                        status = status,
                        summary = if summary.is_empty() {
                            String::new()
                        } else {
                            format!(" — {}", truncate(&summary, 120))
                        }
                    )
                ),
                if status == "done" { Tone::Dim } else { Tone::Warn },
            ),
            TurnItem::ToolDenied { tool, reason, .. } => {
                self.note(
                    format!(
                        "✗ {}",
                        t!(
                            "{tool} refused by the kernel: {reason}",
                            tool = tool,
                            reason = reason
                        )
                    ),
                    Tone::Error,
                )
            }
            TurnItem::Report { report } => {
                for line in report_lines(&report) {
                    self.commit(StyledLine::plain(format!("  {line}")).hang(4));
                }
            }
            TurnItem::PlanApproved {
                plan_version,
                automatic,
            } => self.note(
                t!(
                    "plan version {plan_version} approved{by}",
                    plan_version = plan_version,
                    by = if automatic { t!(" by configuration") } else { "" }
                ),
                Tone::Ok,
            ),
            TurnItem::Waiting { reason, until } => {
                self.notice(starlings_sdk::describe_wait_now(&reason, &until))
            }
            TurnItem::VerifierStarted { round, .. } => self.note(
                if round == 0 {
                    format!("↳ {}", t!("independent verifier started"))
                } else {
                    format!(
                        "↳ {}",
                        t!(
                            "independent verifier started (after repair round {round})",
                            round = round
                        )
                    )
                },
                Tone::Dim,
            ),
            TurnItem::Verified { verdict, checks } => self.note(
                format!(
                    "↳ {}",
                    t!(
                        "verification: {verdict} ({count} check(s))",
                        verdict = verdict,
                        count = checks.as_array().map_or(0, Vec::len)
                    )
                ),
                if verdict == "verified" { Tone::Ok } else { Tone::Warn },
            ),
            TurnItem::RepairStarted { round, failing } => self.note(
                format!(
                    "↳ {}",
                    t!(
                        "repair round {round}: {count} failing check(s) sent back",
                        round = round,
                        count = failing.as_array().map_or(0, Vec::len)
                    )
                ),
                Tone::Warn,
            ),
            TurnItem::Verification { result, .. } => {
                self.note(t!("result: {result}", result = result), Tone::Dim)
            }
            TurnItem::Error { message, .. } => self.note(format!("✗ {message}"), Tone::Error),
            TurnItem::TurnCompleted {
                stop_reason,
                content,
                usage,
                ..
            } => {
                self.end_message();
                let shown = self.turn.as_ref().is_some_and(|turn| turn.shown_text);
                if !shown && !content.trim().is_empty() && stop_reason != StopReason::Failed {
                    self.show_message(&content);
                }
                if let Some(turn) = &mut self.turn {
                    let elapsed = now.saturating_duration_since(turn.started);
                    turn.footer = Some((stop_reason, usage, elapsed));
                    turn.completed = true;
                    turn.tools.clear();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_done(
        &mut self,
        name: &str,
        arguments: &str,
        decision: &str,
        reason: Option<String>,
        duration_ms: u64,
        result_preview: &str,
        error: Option<String>,
    ) {
        let verbosity = self.display.verbosity;
        let failed = decision != "allowed" || error.is_some();
        let repeated = self.last_tool.as_deref() == Some(name);
        self.last_tool = Some(name.to_string());
        // A refused or failed call is always shown.
        if !failed && (verbosity == Verbosity::Off || (verbosity == Verbosity::New && repeated)) {
            return;
        }
        let (argument_columns, result_lines) = match verbosity {
            Verbosity::Verbose => (4_000, VERBOSE_RESULT_LINES),
            Verbosity::Off => (160, 0),
            Verbosity::New | Verbosity::All => (160, RESULT_LINES),
        };
        let (mark, tone, detail) = match (decision, error) {
            ("allowed", Some(error)) => {
                ("✗", Tone::Error, Some(t!("failed: {error}", error = error)))
            }
            ("allowed", None) => ("✓", Tone::Ok, None),
            (decision, _) => (
                "✗",
                Tone::Error,
                Some(match reason {
                    Some(reason) => format!("{decision}: {reason}"),
                    None => decision.to_string(),
                }),
            ),
        };
        let mut line = StyledLine::new()
            .push(format!("{mark} "), tone)
            .push(name, Tone::Tool);
        if !arguments.is_empty() {
            line = line.push(
                format!(" {}", truncate(arguments, argument_columns)),
                Tone::Plain,
            );
        }
        if duration_ms > 0 {
            line = line.push(format!("  {duration_ms} ms"), Tone::Dim);
        }
        self.commit(line.hang(4));
        if let Some(detail) = detail {
            self.commit(
                StyledLine::new()
                    .push("  ⎿ ", Tone::Dim)
                    .push(detail, Tone::Error)
                    .hang(4),
            );
            return;
        }
        let readable = readable_result(result_preview);
        let lines: Vec<&str> = readable
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        if result_lines == 0 {
            return;
        }
        for (index, text) in lines.iter().take(result_lines).enumerate() {
            self.commit(
                StyledLine::new()
                    .push(if index == 0 { "  ⎿ " } else { "    " }, Tone::Dim)
                    .push(truncate(text.trim_end(), 200), Tone::Dim),
            );
        }
        if lines.len() > result_lines {
            self.commit(StyledLine::toned(
                format!(
                    "    … {}",
                    t!("{count} more line(s)", count = lines.len() - result_lines)
                ),
                Tone::Dim,
            ));
        }
    }

    fn footer(
        &mut self,
        stop: StopReason,
        usage: &TurnUsage,
        elapsed: Duration,
        cost: Option<(f64, bool)>,
    ) {
        let mut parts = Vec::new();
        if stop != StopReason::Completed {
            parts.push(stop_name(stop).to_string());
        }
        parts.push(format!("{:.1}s", elapsed.as_secs_f64()));
        parts.push(t!(
            "{count} tokens",
            count = compact_number(u64::from(usage.total_tokens))
        ));
        if let Some((cost, estimated)) = cost {
            parts.push(format!(
                "{}{}",
                if estimated { "≈" } else { "" },
                dollars(cost)
            ));
        }
        if usage.tool_calls > 0 {
            parts.push(t!("{count} tool call(s)", count = usage.tool_calls));
        }
        let tone = match stop {
            StopReason::Failed | StopReason::Rejected => Tone::Error,
            StopReason::Interrupted | StopReason::AwaitingApproval => Tone::Warn,
            StopReason::Completed => Tone::Dim,
        };
        self.commit(StyledLine::toned(
            format!("  ✻ {}", parts.join(" · ")),
            tone,
        ));
    }

    fn request(&mut self, request: ServerRequest) {
        self.answering = false;
        self.typing_changes = false;
        match &request.body {
            ServerRequestBody::ToolApproval {
                tool,
                arguments_summary,
                action,
                origin,
                ..
            } => {
                let who = origin
                    .as_ref()
                    .map(|origin| format!(" ({})", origin.label()))
                    .unwrap_or_default();
                self.commit(
                    StyledLine::new()
                        .push("? ", Tone::Warn)
                        .push(tool.clone(), Tone::Tool)
                        .push(
                            format!(
                                " {}",
                                truncate(&summarize_arguments(arguments_summary), 200)
                            ),
                            Tone::Plain,
                        )
                        .push(
                            t!(
                                "{action}{who} needs your approval",
                                action = action
                                    .as_deref()
                                    .filter(|action| !action.is_empty())
                                    .map(|action| format!("  [{action}]"))
                                    .unwrap_or_default(),
                                who = who
                            ),
                            Tone::Dim,
                        )
                        .hang(4),
                );
            }
            ServerRequestBody::UserQuestion { question, choices } => {
                self.commit(
                    StyledLine::new()
                        .push("? ", Tone::Warn)
                        .push(question.clone(), Tone::Strong)
                        .hang(2),
                );
                for (index, choice) in choices.iter().enumerate() {
                    self.commit(StyledLine::plain(format!("    {}) {choice}", index + 1)).hang(7));
                }
                self.editor.clear();
            }
            ServerRequestBody::PlanApproval {
                plan_version,
                prompt,
                ..
            } => {
                self.commit(
                    StyledLine::new()
                        .push("? ", Tone::Warn)
                        .push(
                            t!(
                                "plan version {plan_version} needs approval",
                                plan_version = plan_version
                            ),
                            Tone::Strong,
                        )
                        .push(format!(" — {prompt}"), Tone::Plain)
                        .hang(4),
                );
            }
        }
        self.pending = Some(request);
        self.attend(t!("the agent is waiting for you"));
    }

    // ---- keys ----

    fn submit(&mut self, text: String, now: Instant) -> ChatAction {
        self.commit(StyledLine::new());
        let mut lines = text.lines();
        let stamp = self.stamp().unwrap_or_default();
        match lines.next() {
            Some(first) => self.commit(
                StyledLine::new()
                    .push("› ", Tone::Accent)
                    .push(stamp, Tone::Dim)
                    .push(first, Tone::User)
                    .hang(2),
            ),
            None => self.commit(StyledLine::toned(
                format!("› {}", t!("continuing the saved run")),
                Tone::Dim,
            )),
        }
        for line in lines {
            self.commit(
                StyledLine::new()
                    .push("  ", Tone::Plain)
                    .push(line, Tone::User)
                    .hang(2),
            );
        }
        self.turn = Some(Turn {
            id: None,
            started: now,
            tools: Vec::new(),
            interrupting: false,
            completed: false,
            shown_text: false,
            footer: None,
        });
        self.notice = None;
        ChatAction::Submit(text)
    }

    /// Start the turn the event loop asks for (`/retry`), as if typed.
    pub fn start(&mut self, text: String, now: Instant) -> ChatAction {
        self.submit(text, now)
    }

    fn interrupt(&mut self) -> Option<ChatAction> {
        let turn = self.turn.as_mut()?;
        turn.interrupting = true;
        self.notice = Some(t!("interrupting…").into());
        Some(ChatAction::Interrupt {
            turn_id: turn.id.clone(),
        })
    }

    fn answer(&mut self, answer: ServerRequestAnswer) -> Option<ChatAction> {
        let request_id = self.pending.as_ref()?.request_id.clone();
        self.answering = true;
        Some(ChatAction::Answer { request_id, answer })
    }

    /// Handle a key or paste. `Some` is I/O for the event loop.
    pub fn on_input(&mut self, input: Input, now: Instant) -> Option<ChatAction> {
        let key = match input {
            Input::Paste(text) => {
                if self.picker.is_none() && self.pending_needs_keys().is_none() {
                    self.editor.paste(&text);
                }
                return None;
            }
            Input::Key(key) => key,
        };
        if key.ctrl && key.code != KeyCode::Char('c') {
            self.exit_armed = None;
        }
        if self.picker.is_some() {
            return self.picker_key(key);
        }
        if self.answering {
            return match (key.code, key.ctrl) {
                (KeyCode::Esc, _) | (KeyCode::Char('c'), true) => self.interrupt(),
                _ => None,
            };
        }
        if let Some(body) = self.pending_needs_keys() {
            return self.request_key(body, key);
        }
        self.editing_key(key, now)
    }

    /// The pending request when it is answered with single keys (a tool
    /// approval, or a plan outside "request changes").
    fn pending_needs_keys(&self) -> Option<ServerRequestBody> {
        let pending = self.pending.as_ref()?;
        match &pending.body {
            ServerRequestBody::ToolApproval { .. } => Some(pending.body.clone()),
            ServerRequestBody::PlanApproval { .. } if !self.typing_changes => {
                Some(pending.body.clone())
            }
            _ => None,
        }
    }

    fn request_key(&mut self, body: ServerRequestBody, key: Key) -> Option<ChatAction> {
        let ctrl_c = key.ctrl && key.code == KeyCode::Char('c');
        match body {
            ServerRequestBody::ToolApproval {
                tool,
                session_rule,
                origin,
                arguments_digest,
                ..
            } => match key.code {
                _ if ctrl_c => self.answer(ServerRequestAnswer::Deny { reason: None }),
                KeyCode::Char('y' | 'Y') => self.answer(ServerRequestAnswer::Approve),
                KeyCode::Char('s' | 'S') if origin.is_none() => {
                    let offer = session_rule?;
                    self.answer(ServerRequestAnswer::ApproveSession {
                        rule: suggested_rule(&offer),
                        approved_by: String::new(),
                    })
                }
                // Always: this exact call is approved now, and the event
                // loop keeps it for later sessions in this workspace.
                KeyCode::Char('a' | 'A') if origin.is_none() && !arguments_digest.is_empty() => {
                    let request_id = self.pending.as_ref()?.request_id.clone();
                    self.answering = true;
                    Some(ChatAction::AnswerAlways {
                        request_id,
                        tool,
                        digest: arguments_digest,
                    })
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                    self.answer(ServerRequestAnswer::Deny { reason: None })
                }
                _ => None,
            },
            ServerRequestBody::PlanApproval { .. } => match key.code {
                _ if ctrl_c => self.interrupt(),
                KeyCode::Esc => self.interrupt(),
                KeyCode::Char('a') => self.answer(ServerRequestAnswer::Approve),
                KeyCode::Char('r') => self.answer(ServerRequestAnswer::Reject),
                KeyCode::Char('c') => {
                    self.typing_changes = true;
                    self.editor.clear();
                    None
                }
                _ => None,
            },
            ServerRequestBody::UserQuestion { .. } => None,
        }
    }

    fn picker_key(&mut self, key: Key) -> Option<ChatAction> {
        let picker = self.picker.as_mut()?;
        let count = picker.visible().len();
        match key.code {
            KeyCode::Esc => self.picker = None,
            _ if key.ctrl && key.code == KeyCode::Char('c') => self.picker = None,
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => picker.selected = (picker.selected + 1).min(count.saturating_sub(1)),
            KeyCode::Enter => {
                let chosen = picker.choose(picker.selected);
                self.picker = None;
                return chosen.and_then(|run| self.chosen(run));
            }
            KeyCode::Char(digit @ '1'..='9') if picker.filter.is_empty() => {
                let chosen = picker.choose(digit as usize - '1' as usize);
                if chosen.is_some() {
                    self.picker = None;
                }
                return chosen.and_then(|run| self.chosen(run));
            }
            KeyCode::Char(character) => {
                picker.filter.push(character);
                picker.selected = 0;
            }
            KeyCode::Backspace => {
                picker.filter.pop();
                picker.selected = 0;
            }
            _ => {}
        }
        None
    }

    fn chosen(&mut self, run: ChoiceRun) -> Option<ChatAction> {
        match run {
            ChoiceRun::Resume(thread) => Some(ChatAction::Resume(thread)),
            ChoiceRun::Command(line) => Some(ChatAction::Command(line)),
            ChoiceRun::Draft(text) => {
                self.editor.set(text);
                None
            }
        }
    }

    fn editing_key(&mut self, key: Key, now: Instant) -> Option<ChatAction> {
        if key.code != KeyCode::Esc {
            self.escaped = None;
        }
        let editor = &mut self.editor;
        match (key.code, key.ctrl, key.alt) {
            // The input in $EDITOR, the command palette, an image from the
            // clipboard: commands of the event loop.
            _ if self.pending.is_none()
                && self.display.push_to_talk.is_some_and(|talk| {
                    (talk.code, talk.ctrl, talk.alt) == (key.code, key.ctrl, key.alt)
                }) =>
            {
                return Some(ChatAction::Command("/voice".into()));
            }
            (KeyCode::Char('g'), true, _) if self.pending.is_none() => {
                let draft = editor.take();
                return Some(ChatAction::Command(format!("/prompt {draft}")));
            }
            (KeyCode::Char('p'), true, _) if self.pending.is_none() => {
                return Some(ChatAction::Command("/palette".into()));
            }
            (KeyCode::Char('v'), true, _) if self.pending.is_none() => {
                return Some(ChatAction::Command("/paste".into()));
            }
            (KeyCode::Char('c'), true, _) => {
                if self.typing_changes {
                    self.typing_changes = false;
                    self.editor.clear();
                    return None;
                }
                if self.turn.is_some() {
                    return self.interrupt();
                }
                if !self.editor.is_empty() {
                    self.editor.clear();
                    return None;
                }
                if self
                    .exit_armed
                    .is_some_and(|armed| now.saturating_duration_since(armed) < EXIT_WINDOW)
                {
                    self.should_quit = true;
                    return Some(ChatAction::Quit);
                }
                self.exit_armed = Some(now);
                self.notice(t!("press Ctrl+C again to exit"));
            }
            (KeyCode::Char('d'), true, _) => {
                if editor.is_empty() && self.turn.is_none() {
                    self.should_quit = true;
                    return Some(ChatAction::Quit);
                }
                editor.delete();
            }
            (KeyCode::Char('l'), true, _) => return Some(ChatAction::ClearScreen),
            (KeyCode::Char('a'), true, _) | (KeyCode::Home, _, _) => editor.home(),
            (KeyCode::Char('e'), true, _) | (KeyCode::End, _, _) => editor.end(),
            (KeyCode::Char('u'), true, _) => editor.kill_to_start(),
            (KeyCode::Char('k'), true, _) => editor.kill_to_end(),
            (KeyCode::Char('w'), true, _) | (KeyCode::Backspace, _, true) => editor.kill_word(),
            (KeyCode::Char('j'), true, _) => editor.newline(),
            (KeyCode::Char('b'), _, true) | (KeyCode::Left, true, _) | (KeyCode::Left, _, true) => {
                editor.word_left()
            }
            (KeyCode::Char('f'), _, true)
            | (KeyCode::Right, true, _)
            | (KeyCode::Right, _, true) => editor.word_right(),
            (KeyCode::Char(_), true, _) => {}
            (KeyCode::Char(character), false, _) => {
                let mut buffer = [0; 4];
                editor.insert(character.encode_utf8(&mut buffer));
            }
            (KeyCode::Backspace, _, _) => editor.backspace(),
            (KeyCode::Delete, _, _) => editor.delete(),
            (KeyCode::Left, _, _) => editor.left(),
            (KeyCode::Right, _, _) => editor.right(),
            (KeyCode::Up, _, _) => editor.up(),
            (KeyCode::Down, _, _) => editor.down(),
            (KeyCode::Tab, _, _) => self.complete(),
            (KeyCode::Esc, _, _) => {
                if self.typing_changes {
                    self.typing_changes = false;
                    self.editor.clear();
                } else if self.turn.is_some() {
                    return self.interrupt();
                } else if self.editor.is_empty()
                    && self.pending.is_none()
                    && self
                        .escaped
                        .take()
                        .is_some_and(|first| now.saturating_duration_since(first) < DOUBLE_ESCAPE)
                {
                    // Esc Esc: the earlier prompts, to edit one and send it again.
                    return Some(ChatAction::Command("/rewind browse".into()));
                } else {
                    self.notice = None;
                    self.escaped = Some(now);
                }
            }
            (KeyCode::Enter, _, _) => {
                if key.alt || key.shift {
                    editor.newline();
                    return None;
                }
                if editor.text().ends_with('\\') {
                    editor.backspace();
                    editor.newline();
                    return None;
                }
                return self.enter(now);
            }
            _ => {}
        }
        None
    }

    fn enter(&mut self, now: Instant) -> Option<ChatAction> {
        let text = self.editor.take();
        let trimmed = text.trim();
        if let Some(pending) = self.pending.clone() {
            // A question, or the changes asked for a plan.
            if trimmed.is_empty() {
                return None;
            }
            self.commit(
                StyledLine::new()
                    .push("  › ", Tone::Accent)
                    .push(trimmed, Tone::User)
                    .hang(4),
            );
            let answer = match &pending.body {
                ServerRequestBody::UserQuestion { choices, .. } => ServerRequestAnswer::Answer {
                    text: trimmed
                        .parse::<usize>()
                        .ok()
                        .and_then(|number| number.checked_sub(1))
                        .and_then(|index| choices.get(index).cloned())
                        .unwrap_or_else(|| trimmed.to_string()),
                },
                _ => {
                    self.typing_changes = false;
                    ServerRequestAnswer::RequestChanges {
                        feedback: trimmed.to_string(),
                    }
                }
            };
            return self.answer(answer);
        }
        if trimmed.is_empty() {
            return None;
        }
        self.editor.remember(trimmed);
        if trimmed.starts_with('/') && !trimmed.starts_with("//") {
            return self.slash(trimmed);
        }
        // `!command` runs in a shell, also while the agent works.
        if trimmed.len() > 1 && trimmed.starts_with('!') {
            self.commit(
                StyledLine::new()
                    .push("› ", Tone::Dim)
                    .push(trimmed, Tone::Dim)
                    .hang(2),
            );
            return Some(ChatAction::Command(trimmed.to_string()));
        }
        if let Some(turn) = &self.turn {
            let target = turn.id.clone().filter(|_| !turn.completed);
            let text = trimmed.to_string();
            self.commit(
                StyledLine::new()
                    .push("› ", Tone::Dim)
                    .push(text.clone(), Tone::Dim)
                    .hang(2),
            );
            return match (self.display.busy, target) {
                (Busy::Steer, Some(turn_id)) => Some(ChatAction::Steer { turn_id, text }),
                (Busy::Interrupt, Some(_)) => {
                    self.queued.push_front(text);
                    self.interrupt()
                }
                _ => {
                    self.queued.push_back(text);
                    None
                }
            };
        }
        Some(self.submit(text.trim_end().to_string(), now))
    }

    fn slash(&mut self, line: &str) -> Option<ChatAction> {
        let name = line.split_whitespace().next().unwrap_or("");
        match name {
            "/help" | "/?" => {
                self.help(line[name.len()..].trim());
                None
            }
            // `/q TEXT` queues a prompt; `/q` alone leaves.
            "/quit" | "/exit" | "/q" if name != "/q" || line.trim() == "/q" => {
                self.should_quit = true;
                Some(ChatAction::Quit)
            }
            _ => {
                self.commit(
                    StyledLine::new()
                        .push("› ", Tone::Dim)
                        .push(line, Tone::Dim),
                );
                Some(ChatAction::Command(line.to_string()))
            }
        }
    }

    /// The commands and keys; with `filter`, the commands that mention it.
    fn help(&mut self, filter: &str) {
        let filter = filter.to_lowercase();
        let commands = self.commands;
        let matching: Vec<_> = commands
            .iter()
            .filter(|(usage, description)| {
                usage.to_lowercase().contains(&filter)
                    || description.to_lowercase().contains(&filter)
            })
            .collect();
        self.commit(StyledLine::new());
        if matching.is_empty() {
            self.commit(StyledLine::toned(
                t!("No command mentions {filter}.", filter = filter),
                Tone::Dim,
            ));
            return;
        }
        self.commit(StyledLine::toned(t!("Commands"), Tone::Heading));
        for (usage, description) in matching {
            self.commit(
                StyledLine::new()
                    .push(column(usage, 32), Tone::Accent)
                    .push(*description, Tone::Plain)
                    .hang(34),
            );
        }
        if !filter.is_empty() {
            return;
        }
        self.commit(StyledLine::toned(t!("Keys"), Tone::Heading));
        for (keys, description) in [
            (
                "Enter",
                t!("send; while the agent works, add it to the running turn"),
            ),
            ("Alt+Enter, Ctrl+J, \\ Enter", t!("new line")),
            (
                "Esc, Ctrl+C",
                t!("interrupt the agent; Ctrl+C twice at an empty prompt exits"),
            ),
            ("Up / Down", t!("earlier input; move between lines")),
            ("Tab", t!("complete a command")),
            (
                "Ctrl+A/E/U/K/W",
                t!("start/end of line, delete to start/end, delete word"),
            ),
            ("Ctrl+L", t!("clear the screen")),
            ("Ctrl+D", t!("exit at an empty prompt")),
            ("Ctrl+G", t!("write the message in your editor ($EDITOR)")),
            ("Ctrl+P", t!("the command palette")),
            ("Ctrl+V", t!("attach the image on the clipboard")),
            (
                "Ctrl+T",
                t!("push to talk: record a spoken message (chat.push_to_talk)"),
            ),
            ("Esc Esc", t!("earlier prompts: edit one and send it again")),
            (
                "!command",
                t!("run a shell command; @path or @url adds its text"),
            ),
            (
                "y / s / a / n",
                t!("at an approval: allow once, for this session, always, deny"),
            ),
        ] {
            self.commit(
                StyledLine::new()
                    .push(column(keys, 32), Tone::Accent)
                    .push(description, Tone::Plain)
                    .hang(34),
            );
        }
    }

    fn matching_commands(&self) -> Vec<(&'static str, &'static str)> {
        let text = self.editor.text();
        if !text.starts_with('/') || text.contains(char::is_whitespace) {
            return Vec::new();
        }
        self.commands
            .iter()
            .filter(|(usage, _)| usage.starts_with(text))
            .copied()
            .collect()
    }

    fn complete(&mut self) {
        let matches = self.matching_commands();
        let names: Vec<&str> = matches
            .iter()
            .map(|(usage, _)| usage.split_whitespace().next().unwrap_or(usage))
            .collect();
        let Some(first) = names.first() else {
            return;
        };
        let common = names.iter().fold(first.to_string(), |common, name| {
            common
                .chars()
                .zip(name.chars())
                .take_while(|(left, right)| left == right)
                .map(|(character, _)| character)
                .collect()
        });
        if names.len() == 1 {
            self.editor.set(format!("{common} "));
        } else if common.len() > self.editor.text().len() {
            self.editor.set(common);
        }
    }

    // ---- frame ----

    /// The next frame at `width` columns: the lines committed since the last
    /// frame, and the live area.
    pub fn frame(&mut self, width: usize, now: Instant) -> Frame {
        let width = width.max(20);
        let mut live: Vec<StyledLine> = Vec::new();
        if !self.partial.is_empty() {
            if let Some(line) = self.markdown.peek(&self.partial, self.message_start) {
                if self.message_start {
                    live.push(StyledLine::new());
                }
                live.push(line);
            }
        }
        if let Some(turn) = &self.turn {
            for tool in &turn.tools {
                let elapsed = now.saturating_duration_since(tool.started);
                live.push(
                    StyledLine::new()
                        .push(format!("{} ", spinner(elapsed)), Tone::Accent)
                        .push(tool.name.clone(), Tone::Tool)
                        .push(
                            format!(
                                " {}",
                                truncate(
                                    &tool.arguments,
                                    width.saturating_sub(tool.name.width() + 16)
                                )
                            ),
                            Tone::Plain,
                        )
                        .push(format!("  {:.1}s", elapsed.as_secs_f64()), Tone::Dim),
                );
            }
        }
        for text in &self.queued {
            live.push(
                StyledLine::new()
                    .push(format!("  ⧗ {} ", t!("queued:")), Tone::Dim)
                    .push(truncate(text, width.saturating_sub(14)), Tone::Dim),
            );
        }
        for panel in &self.panels {
            let mut line = StyledLine::new();
            let mut room = width;
            for span in &panel.spans {
                let text = truncate(&span.text, room);
                room = room.saturating_sub(text.width());
                line = line.push(text, span.tone);
            }
            live.push(line);
        }
        if let Some(picker) = &self.picker {
            live.push(StyledLine::new());
            live.push(
                StyledLine::new()
                    .push(picker.title.clone(), Tone::Heading)
                    .push(
                        if picker.filter.is_empty() {
                            format!("  {}", t!("↑/↓ Enter · 1-9 · type to filter · Esc"))
                        } else {
                            format!("  {}", t!("filter: {filter}", filter = picker.filter))
                        },
                        Tone::Dim,
                    ),
            );
            let visible = picker.visible();
            let start = picker.selected.saturating_sub(7);
            for (index, item) in visible.iter().enumerate().skip(start).take(8) {
                let selected = index == picker.selected;
                live.push(
                    StyledLine::new()
                        .push(if selected { "› " } else { "  " }, Tone::Accent)
                        .push(format!("{} ", index + 1), Tone::Dim)
                        .push(
                            truncate(&item.label, width.saturating_sub(40)),
                            if selected { Tone::Strong } else { Tone::Plain },
                        )
                        .push(
                            format!(
                                "  {}",
                                truncate(
                                    &item.detail,
                                    width
                                        .saturating_sub(item.label.width().min(width) + 8)
                                        .max(36)
                                )
                            ),
                            Tone::Dim,
                        ),
                );
            }
            if visible.is_empty() {
                live.push(StyledLine::toned(
                    format!("  {}", t!("nothing matches")),
                    Tone::Dim,
                ));
            }
        }
        let matches = self.matching_commands();
        if !matches.is_empty() && self.pending.is_none() {
            for (usage, description) in matches.iter().take(8) {
                live.push(
                    StyledLine::new()
                        .push(column(usage, 28), Tone::Accent)
                        .push(truncate(description, width.saturating_sub(32)), Tone::Dim),
                );
            }
        }
        // The prompt line: the input, or the keys of a pending request.
        live.push(StyledLine::toned("─".repeat(width), Tone::Dim));
        let input_row = live.len();
        let mut cursor = None;
        match self.pending_needs_keys() {
            Some(ServerRequestBody::ToolApproval {
                session_rule,
                origin,
                ..
            }) => {
                let mut line = StyledLine::new()
                    .push(format!("{} ", t!("allow?")), Tone::Warn)
                    .push("y", Tone::Accent)
                    .push(format!(" {}  ", t!("once")), Tone::Plain);
                if let (Some(offer), None) = (&session_rule, &origin) {
                    line = line.push("s", Tone::Accent).push(
                        format!(
                            " {}  ",
                            t!("this session ({rule})", rule = session_rule_label(offer))
                        ),
                        Tone::Plain,
                    );
                }
                if origin.is_none() {
                    line = line.push("a", Tone::Accent).push(
                        format!(" {}  ", t!("always (this exact call, here)")),
                        Tone::Plain,
                    );
                }
                live.push(
                    line.push("n", Tone::Accent)
                        .push(format!(" {}", t!("deny")), Tone::Plain)
                        .hang(7),
                );
            }
            Some(_) => live.push(
                StyledLine::new()
                    .push(format!("{} ", t!("plan?")), Tone::Warn)
                    .push("a", Tone::Accent)
                    .push(format!(" {}  ", t!("approve")), Tone::Plain)
                    .push("c", Tone::Accent)
                    .push(format!(" {}  ", t!("request changes")), Tone::Plain)
                    .push("r", Tone::Accent)
                    .push(format!(" {}  ", t!("reject")), Tone::Plain)
                    .push("esc", Tone::Accent)
                    .push(format!(" {}", t!("interrupt")), Tone::Plain),
            ),
            None => {
                let prompt = match self.pending.as_ref().map(|pending| &pending.body) {
                    Some(ServerRequestBody::UserQuestion { .. }) => {
                        StyledLine::toned(format!("{} › ", t!("answer")), Tone::Warn)
                    }
                    Some(_) => StyledLine::toned(format!("{} › ", t!("changes")), Tone::Warn),
                    None => StyledLine::toned("› ", Tone::Accent),
                };
                let (rows, at) = self.editor.render(&prompt, width);
                cursor = Some(Cursor {
                    row: input_row + at.row,
                    column: at.column,
                });
                live.extend(rows);
            }
        }
        if self.display.statusbar || self.notice.is_some() || self.turn.is_some() {
            live.push(self.status_line(width, now));
        }
        Frame {
            commit: std::mem::take(&mut self.commit),
            live,
            cursor,
        }
    }

    fn status_line(&self, width: usize, now: Instant) -> StyledLine {
        let status = &self.status;
        let mut left: Vec<(String, Tone)> = Vec::new();
        if let Some((resting, working)) = &self.display.pet {
            let face = if self.turn.is_some() {
                working
            } else {
                resting
            };
            left.push((face.clone(), Tone::Accent));
        }
        if !status.model.is_empty() {
            left.push((status.model.clone(), Tone::Accent));
        }
        if let Some((used, 0)) = status.context {
            left.push((
                t!("ctx {used}", used = compact_number(u64::from(used))),
                Tone::Dim,
            ));
        }
        if let Some((used, max)) = status.context.filter(|(_, max)| *max > 0) {
            let percent = (f64::from(used) * 100.0 / f64::from(max)).round() as u64;
            let filled = (percent as usize / 10).min(10);
            left.push((
                t!(
                    "ctx {bar} {used}/{max} {percent}%",
                    bar = format!("{}{}", "▰".repeat(filled), "▱".repeat(10 - filled)),
                    used = compact_number(u64::from(used)),
                    max = compact_number(u64::from(max)),
                    percent = percent
                ),
                if percent >= 85 { Tone::Warn } else { Tone::Dim },
            ));
        }
        if status.tokens > 0 {
            left.push((
                t!("{tokens} tok", tokens = compact_number(status.tokens)),
                Tone::Dim,
            ));
        }
        if let Some((cost, estimated)) = status.cost {
            left.push((
                format!("{}{}", if estimated { "≈" } else { "" }, dollars(cost)),
                Tone::Dim,
            ));
        }
        if status.orchestrated {
            left.push((t!("orchestrated").into(), Tone::Warn));
        }
        if status.dry_run {
            left.push((t!("dry run").into(), Tone::Warn));
        }
        if let Some(battery) = &self.display.battery {
            left.push((battery.clone(), Tone::Dim));
        }
        if self.display.timestamps {
            left.push(((self.clock)(), Tone::Dim));
        }
        let right = match (&self.turn, &self.notice) {
            (_, Some(notice)) => (notice.clone(), Tone::Warn),
            (Some(turn), None) => {
                let elapsed = now.saturating_duration_since(turn.started);
                (
                    format!(
                        "{} {}",
                        spinner(elapsed),
                        t!(
                            "{state} {seconds}s · esc to interrupt",
                            state = if turn.interrupting {
                                t!("interrupting")
                            } else if self.pending.is_some() {
                                t!("waiting for you")
                            } else {
                                t!("working")
                            },
                            seconds = format!("{:.0}", elapsed.as_secs_f64().floor())
                        )
                    ),
                    Tone::Accent,
                )
            }
            (None, None) => ("/help".to_string(), Tone::Dim),
        };
        // Drop the least important segments until the line fits.
        let separator = " · ";
        let fits = |left: &[(String, Tone)]| {
            left.iter().map(|(text, _)| text.width()).sum::<usize>()
                + separator.width() * left.len().saturating_sub(1)
                + right.0.width()
                + 2
                <= width
        };
        while !fits(&left) && left.len() > 1 {
            left.remove(left.len() - 1);
        }
        let mut line = StyledLine::new();
        let mut used = 0;
        for (index, (text, tone)) in left.iter().enumerate() {
            if index > 0 {
                line = line.push(separator, Tone::Dim);
                used += separator.width();
            }
            line = line.push(text.clone(), *tone);
            used += text.width();
        }
        let room = width.saturating_sub(used + 1);
        let right_text = truncate(&right.0, room);
        let pad = width.saturating_sub(used + right_text.width());
        line.push(" ".repeat(pad), Tone::Plain)
            .push(right_text, right.1)
    }
}

fn spinner(elapsed: Duration) -> &'static str {
    SPINNER[(elapsed.as_millis() / 80) as usize % SPINNER.len()]
}

/// The recent messages of a conversation being resumed, as transcript
/// lines: each message of yours on one line, the agent's first lines.
pub fn transcript(thread: &str, history: &[(String, String)]) -> Vec<StyledLine> {
    let mut lines = vec![
        StyledLine::new(),
        StyledLine::toned(
            t!(
                "── conversation {id} ──",
                id = thread.get(..8).unwrap_or(thread)
            ),
            Tone::Dim,
        ),
    ];
    for (role, text) in history {
        if role == "user" {
            let first = text.lines().next().unwrap_or("");
            let more = if text.lines().nth(1).is_some() {
                " …"
            } else {
                ""
            };
            lines.push(StyledLine::new());
            lines.push(
                StyledLine::new()
                    .push("› ", Tone::Accent)
                    .push(truncate(first, 200), Tone::User)
                    .push(more, Tone::Dim)
                    .hang(2),
            );
            continue;
        }
        let mut markdown = Markdown::default();
        let mut first = true;
        let total = text.trim_end().lines().count();
        for line in text.trim_end().lines().take(12) {
            if first {
                lines.push(StyledLine::new());
            }
            if let Some(line) = markdown.line(line, std::mem::replace(&mut first, false)) {
                lines.push(line);
            }
        }
        if total > 12 {
            lines.push(StyledLine::toned(
                format!("  … {}", t!("{count} more line(s)", count = total - 12)),
                Tone::Dim,
            ));
        }
    }
    lines
}

/// The first lines of a session.
pub fn banner(
    version: &str,
    model: &str,
    provider: &str,
    workspace: &str,
    thread: &str,
) -> Vec<StyledLine> {
    vec![
        StyledLine::new()
            .push("✦ ", Tone::Accent)
            .push("Starlings", Tone::Heading)
            .push(format!(" {version}"), Tone::Dim),
        StyledLine::new()
            .push(format!("  {} ", t!("model")), Tone::Dim)
            .push(model, Tone::Plain)
            .push(format!(" · {} ", t!("provider")), Tone::Dim)
            .push(provider, Tone::Plain),
        StyledLine::new()
            .push(format!("  {} ", t!("workspace")), Tone::Dim)
            .push(workspace, Tone::Plain)
            .push(format!(" · {} ", t!("conversation")), Tone::Dim)
            .push(thread.get(..8).unwrap_or(thread), Tone::Plain),
        StyledLine::toned(
            format!(
                "  {}",
                t!("Enter send · Alt+Enter new line · Esc interrupt · /help commands")
            ),
            Tone::Dim,
        )
        .hang(2),
    ]
}

#[cfg(test)]
mod tests;
