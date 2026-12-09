//! Work that goes on without a new message from the person: queued
//! prompts, a standing goal, a loop, background conversations and side
//! questions.
//!
//! The client asks [`next`] for the next prompt whenever the conversation
//! is idle (after a turn, and on a timer for loops); the order is the
//! queue, then the goal, then a loop that is due.

use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel::agent::AgentKernel as _;
use kernel::conversation::{ClientCapabilities, TurnMode};
use kernel::AgentId;
use starlings_tui::chat::{StyledLine, Tone};

use super::{lines, short, text, turn, Session, State};
use crate::commands::{new_conversation, recent_history, Chat, Outcome};

/// The first line of a reply that ends a goal.
pub const GOAL_ACHIEVED: &str = "GOAL ACHIEVED";
/// The first line of a reply that pauses a goal for the person.
pub const GOAL_BLOCKED: &str = "GOAL BLOCKED";

/// A goal the agent works on turn after turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub text: String,
    /// What must hold for it to be achieved, besides the text.
    pub criteria: Vec<String>,
    /// Turns it has taken by itself.
    pub turns: u32,
    pub paused: bool,
}

/// A prompt that runs again every so often.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat {
    pub prompt: String,
    pub every: Duration,
    pub next: Instant,
    pub runs: u32,
    /// Stop after this many runs.
    pub times: Option<u32>,
    /// Stop when a reply contains this.
    pub until: Option<String>,
    pub paused: bool,
}

/// A prompt running in a conversation of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Background {
    pub id: u64,
    pub prompt: String,
    pub thread: Option<AgentId>,
    pub started: Instant,
    /// How it ended, once it has.
    pub ended: Option<String>,
    /// A side question: its conversation is not kept.
    pub side: bool,
}

/// What a turn was started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    User,
    Queue,
    Goal,
    Repeat,
}

/// How the turn that just ran ended, for [`next`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnEnd {
    /// The agent's final text.
    pub reply: String,
    /// The person stopped it, or it failed.
    pub stopped: bool,
}

/// Whether `/name` starts work, which `/pause` holds back.
pub fn starts_work(name: &str) -> bool {
    matches!(
        name,
        "/bg"
            | "/background"
            | "/btw"
            | "/loop"
            | "/goal"
            | "/retry"
            | "/continue"
            | "/init"
            | "/learn"
            | "/review"
            | "/moa"
            | "/steer"
            | "/s"
    )
}

/// `5m`, `30s`, `2h`, `1d`, `90` (seconds).
pub fn parse_interval(word: &str) -> Option<Duration> {
    let (digits, unit) = match word.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((index, _)) => word.split_at(index),
        None => (word, "s"),
    };
    let count: u64 = digits.parse().ok()?;
    let seconds = match unit {
        "s" | "sec" | "secs" => 1,
        "m" | "min" | "mins" => 60,
        "h" | "hr" | "hrs" => 3_600,
        "d" | "day" | "days" => 86_400,
        _ => return None,
    };
    (count > 0).then(|| Duration::from_secs(count.saturating_mul(seconds)))
}

fn spoken(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m", seconds / 60),
        3_600..86_400 => format!(
            "{}h{}",
            seconds / 3_600,
            match seconds % 3_600 / 60 {
                0 => String::new(),
                minutes => format!("{minutes}m"),
            }
        ),
        _ => format!("{}d", seconds / 86_400),
    }
}

pub(crate) fn first_line(text: &str, columns: usize) -> String {
    starlings_tui::chat::truncate(text.lines().next().unwrap_or("").trim(), columns)
}

fn goal_prompt(goal: &Goal, first: bool) -> String {
    let mut prompt = if first {
        format!("Your standing goal:\n{}\n", goal.text)
    } else {
        format!("Continue toward the standing goal:\n{}\n", goal.text)
    };
    if !goal.criteria.is_empty() {
        prompt.push_str("\nIt is achieved only when all of these hold:\n");
        for criterion in &goal.criteria {
            prompt.push_str(&format!("- {criterion}\n"));
        }
    }
    prompt.push_str(&format!(
        "\nDo the next piece of work now. When the goal is fully achieved, start your reply with \
         the line {GOAL_ACHIEVED} and say what was done. If you cannot go on without the user, \
         start your reply with the line {GOAL_BLOCKED} and say what you need."
    ));
    prompt
}

/// The next prompt to run by itself, if any. `ended` is the turn that just
/// ran; `None` on a timer check. The conversation must be idle.
pub fn next(session: &Session, ended: Option<&TurnEnd>, now: Instant) -> Option<String> {
    let mut guard = session.lock();
    let state = &mut *guard;
    if let Some(ended) = ended {
        settle(state, ended);
    }
    if state.paused.is_some() {
        return None;
    }
    if let Some(prompt) = state.queue.pop_front() {
        state.last_work = Kind::Queue;
        return Some(prompt);
    }
    // The goal goes on only from the end of a turn, never from a timer.
    if ended.is_some() {
        let limit = state.settings.goal_max_turns;
        if let Some(goal) = state.goal.as_mut().filter(|goal| !goal.paused) {
            if limit > 0 && goal.turns >= limit {
                goal.paused = true;
                let turns = goal.turns;
                state.notices.push(format!(
                    "The goal is paused after {turns} turns (chat.goal_max_turns). /goal resume goes on."
                ));
            } else {
                goal.turns += 1;
                let prompt = goal_prompt(goal, false);
                state.last_work = Kind::Goal;
                return Some(prompt);
            }
        }
    }
    if let Some(repeat) = state.repeat.as_mut().filter(|repeat| !repeat.paused) {
        if now >= repeat.next {
            repeat.runs += 1;
            repeat.next = now + repeat.every;
            let prompt = repeat.prompt.clone();
            state.last_work = Kind::Repeat;
            return Some(prompt);
        }
    }
    state.last_work = Kind::User;
    None
}

/// Fold the end of a turn into the goal and the loop.
fn settle(state: &mut State, ended: &TurnEnd) {
    let first = ended
        .reply
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .trim_matches(['*', '#', ' ', ':', '.'])
        .to_uppercase();
    if let Some(goal) = state.goal.as_mut() {
        if first.starts_with(GOAL_ACHIEVED) {
            let turns = goal.turns;
            state.goal = None;
            state
                .notices
                .push(format!("Goal achieved after {turns} turn(s) of its own."));
        } else if first.starts_with(GOAL_BLOCKED) && !goal.paused {
            goal.paused = true;
            state
                .notices
                .push("The goal is paused: the agent needs you. /goal resume goes on.".into());
        } else if ended.stopped && !goal.paused {
            goal.paused = true;
            state
                .notices
                .push("The goal is paused: the turn was stopped. /goal resume goes on.".into());
        }
    }
    if state.last_work == Kind::Repeat {
        if let Some(repeat) = &state.repeat {
            let met = repeat
                .until
                .as_ref()
                .is_some_and(|until| ended.reply.to_lowercase().contains(&until.to_lowercase()));
            let done = repeat.times.is_some_and(|times| repeat.runs >= times);
            if met || done {
                let runs = repeat.runs;
                state.repeat = None;
                state.notices.push(format!(
                    "The loop ended after {runs} run(s){}.",
                    if met {
                        ": the reply had what it waited for"
                    } else {
                        ""
                    }
                ));
            }
        }
    }
}

/// When the next timer check is worth making: a loop is waiting.
pub fn next_due(session: &Session) -> Option<Instant> {
    let state = session.lock();
    state
        .repeat
        .as_ref()
        .filter(|repeat| !repeat.paused && state.paused.is_none())
        .map(|repeat| repeat.next)
}

/// The lines above the input.
pub fn panels(state: &State, now: Instant) -> Vec<StyledLine> {
    let mut panels = Vec::new();
    if let Some(reason) = &state.paused {
        panels.push(StyledLine::toned(
            format!("  ⏸ paused: {reason}"),
            Tone::Warn,
        ));
    }
    if let Some(goal) = &state.goal {
        panels.push(
            StyledLine::new()
                .push("  ◎ goal: ", Tone::Accent)
                .push(first_line(&goal.text, 200), Tone::Plain)
                .push(
                    format!(
                        "  turn {}{}",
                        goal.turns,
                        if goal.paused { " · paused" } else { "" }
                    ),
                    Tone::Dim,
                ),
        );
    }
    if let Some(repeat) = &state.repeat {
        let when = if repeat.paused {
            "paused".to_string()
        } else {
            format!(
                "next in {}",
                spoken(repeat.next.saturating_duration_since(now))
            )
        };
        panels.push(
            StyledLine::new()
                .push("  ↻ loop: ", Tone::Accent)
                .push(first_line(&repeat.prompt, 200), Tone::Plain)
                .push(
                    format!(
                        "  every {} · {when} · run {}{}",
                        spoken(repeat.every),
                        repeat.runs,
                        repeat
                            .times
                            .map(|times| format!("/{times}"))
                            .unwrap_or_default()
                    ),
                    Tone::Dim,
                ),
        );
    }
    for prompt in &state.queue {
        panels.push(
            StyledLine::new()
                .push("  ⧗ queued: ", Tone::Dim)
                .push(first_line(prompt, 200), Tone::Dim),
        );
    }
    for job in state.background.iter().filter(|job| job.ended.is_none()) {
        panels.push(
            StyledLine::new()
                .push(
                    format!("  ⚙ {} {}: ", if job.side { "btw" } else { "bg" }, job.id),
                    Tone::Accent,
                )
                .push(first_line(&job.prompt, 200), Tone::Plain)
                .push(
                    format!("  {}", spoken(now.saturating_duration_since(job.started))),
                    Tone::Dim,
                ),
        );
    }
    if !state.attachments.is_empty() {
        let names: Vec<&str> = state
            .attachments
            .iter()
            .map(|attachment| attachment.name.as_str())
            .collect();
        panels.push(
            StyledLine::new()
                .push("  ⧉ attached: ", Tone::Accent)
                .push(names.join(", "), Tone::Plain)
                .push("  goes with your next message", Tone::Dim),
        );
    }
    panels
}

/// The agent's todo list as panel lines (unfinished first, at most six).
pub fn todo_panel(chat: &Chat) -> Vec<StyledLine> {
    use kernel::vfs::data::{TodoItem, TodoStatus, TODO_KV_KEY};
    let Ok(Some(stored)) = chat.kernel.context_manager.kv_get(chat.thread, TODO_KV_KEY) else {
        return Vec::new();
    };
    let items: Vec<TodoItem> = serde_json::from_str(&stored)
        .or_else(|_| {
            serde_json::from_str::<serde_json::Value>(&stored)
                .and_then(|value| serde_json::from_value(value["items"].clone()))
        })
        .unwrap_or_default();
    if items.is_empty() || items.iter().all(|item| item.status == TodoStatus::Done) {
        return Vec::new();
    }
    let done = items
        .iter()
        .filter(|item| item.status == TodoStatus::Done)
        .count();
    let mut panel = vec![StyledLine::toned(
        format!("  todo {done}/{}", items.len()),
        Tone::Dim,
    )];
    let open: Vec<&TodoItem> = items
        .iter()
        .filter(|item| item.status != TodoStatus::Done)
        .collect();
    for item in open.iter().take(6) {
        let (mark, tone) = match item.status {
            TodoStatus::InProgress => ("  ▸ ", Tone::Accent),
            _ => ("  ☐ ", Tone::Dim),
        };
        panel.push(
            StyledLine::new()
                .push(mark, tone)
                .push(first_line(&item.text, 200), Tone::Plain),
        );
    }
    if open.len() > 6 {
        panel.push(StyledLine::toned(
            format!("    … {} more", open.len() - 6),
            Tone::Dim,
        ));
    }
    panel
}

// ---- commands ----

/// `/queue`.
pub fn queue(chat: &mut Chat, argument: &str) -> Outcome {
    let mut guard = chat.session.lock();
    let state = &mut *guard;
    let mut words = argument.split_whitespace();
    let listing = |state: &State| {
        if state.queue.is_empty() {
            vec![
                "The queue is empty. /queue PROMPT adds one; it runs when this turn ends."
                    .to_string(),
            ]
        } else {
            state
                .queue
                .iter()
                .enumerate()
                .map(|(index, prompt)| format!("  {}. {}", index + 1, first_line(prompt, 160)))
                .collect()
        }
    };
    let index = |word: Option<&str>, state: &State| {
        word.and_then(|word| word.parse::<usize>().ok())
            .and_then(|number| number.checked_sub(1))
            .filter(|index| *index < state.queue.len())
    };
    match words.next() {
        None | Some("list") if argument.is_empty() || argument == "list" => lines(listing(state)),
        Some("clear") if words.clone().next().is_none() => {
            let count = state.queue.len();
            state.queue.clear();
            text(format!("Cleared {count} queued prompt(s)."))
        }
        Some("rm" | "remove") => match index(words.next(), state) {
            Some(index) => {
                state.queue.remove(index);
                lines(listing(state))
            }
            None => text("Use: /queue rm N (see /queue list)"),
        },
        Some("move") => match (index(words.next(), state), index(words.next(), state)) {
            (Some(from), Some(to)) => {
                if let Some(prompt) = state.queue.remove(from) {
                    state.queue.insert(to, prompt);
                }
                lines(listing(state))
            }
            _ => text("Use: /queue move FROM TO"),
        },
        Some("edit") => match index(words.next(), state) {
            Some(index) => {
                let replacement = words.collect::<Vec<_>>().join(" ");
                if replacement.is_empty() {
                    return text("Use: /queue edit N NEW TEXT");
                }
                state.queue[index] = replacement;
                lines(listing(state))
            }
            None => text("Use: /queue edit N NEW TEXT"),
        },
        Some(first) => {
            let prompt = match first {
                "add" => argument["add".len()..].trim(),
                _ => argument,
            };
            if prompt.is_empty() {
                return text("Use: /queue PROMPT");
            }
            state.queue.push_back(prompt.to_string());
            text(format!(
                "Queued as number {}; it runs when the conversation is idle.",
                state.queue.len()
            ))
        }
        None => lines(listing(state)),
    }
}

/// `/goal`.
pub fn goal(chat: &mut Chat, argument: &str) -> Outcome {
    let mut guard = chat.session.lock();
    let state = &mut *guard;
    let (first, rest) = match argument.split_once(char::is_whitespace) {
        Some((first, rest)) => (first, rest.trim()),
        None => (argument, ""),
    };
    let status = |goal: &Goal| {
        let mut shown = vec![format!(
            "Goal ({} turn(s) of its own{}): {}",
            goal.turns,
            if goal.paused { ", paused" } else { "" },
            goal.text
        )];
        for (index, criterion) in goal.criteria.iter().enumerate() {
            shown.push(format!("  {}. {criterion}", index + 1));
        }
        shown
    };
    const NONE: &str = "No goal. /goal TEXT sets one: the agent keeps working on it turn after turn until it is achieved.";
    match (first, state.goal.as_mut()) {
        ("" | "show" | "status", Some(goal)) if rest.is_empty() => lines(status(goal)),
        ("" | "show" | "status" | "pause" | "resume" | "clear" | "add" | "remove", None)
            if rest.is_empty() || matches!(first, "add" | "remove") =>
        {
            text(NONE)
        }
        ("pause", Some(goal)) if rest.is_empty() => {
            goal.paused = true;
            text("Goal paused. /goal resume goes on.")
        }
        ("resume", Some(goal)) if rest.is_empty() => {
            goal.paused = false;
            goal.turns += 1;
            let prompt = goal_prompt(goal, false);
            state.last_work = Kind::Goal;
            turn(vec!["Goal resumed.".into()], prompt)
        }
        ("clear" | "off" | "stop", Some(_)) if rest.is_empty() => {
            state.goal = None;
            text("Goal cleared.")
        }
        ("add", Some(goal)) if !rest.is_empty() => {
            goal.criteria.push(rest.to_string());
            lines(status(goal))
        }
        ("remove", Some(goal)) if !rest.is_empty() => {
            if rest == "all" {
                goal.criteria.clear();
            } else {
                match rest
                    .parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
                    .filter(|index| *index < goal.criteria.len())
                {
                    Some(index) => {
                        goal.criteria.remove(index);
                    }
                    None => return text("Use: /goal remove N|all"),
                }
            }
            lines(status(goal))
        }
        _ => {
            let stated = argument.strip_prefix("--").unwrap_or(argument).trim();
            if stated.is_empty() {
                return text("Use: /goal TEXT");
            }
            let goal = Goal {
                text: stated.to_string(),
                criteria: Vec::new(),
                turns: 1,
                paused: false,
            };
            let prompt = goal_prompt(&goal, true);
            state.goal = Some(goal);
            state.last_work = Kind::Goal;
            turn(
                vec!["Goal set. The agent works on it until it is achieved; Esc pauses it, /goal clear drops it.".into()],
                prompt,
            )
        }
    }
}

/// `/loop`.
pub fn repeat(chat: &mut Chat, argument: &str) -> Outcome {
    let mut guard = chat.session.lock();
    let state = &mut *guard;
    let now = Instant::now();
    match (argument, state.repeat.as_mut()) {
        ("" | "status", None) => text("No loop. /loop 10m PROMPT runs PROMPT every ten minutes."),
        ("" | "status", Some(repeat)) => text(format!(
            "Loop: every {}, {} run(s){}{}, {}: {}",
            spoken(repeat.every),
            repeat.runs,
            repeat
                .times
                .map(|times| format!(" of {times}"))
                .unwrap_or_default(),
            repeat
                .until
                .as_ref()
                .map(|until| format!(", until a reply contains `{until}`"))
                .unwrap_or_default(),
            if repeat.paused {
                "paused".to_string()
            } else {
                format!(
                    "next in {}",
                    spoken(repeat.next.saturating_duration_since(now))
                )
            },
            repeat.prompt
        )),
        ("pause" | "resume" | "stop", None) => text("No loop is running."),
        ("pause", Some(repeat)) => {
            repeat.paused = true;
            text("Loop paused. /loop resume goes on.")
        }
        ("resume", Some(repeat)) => {
            repeat.paused = false;
            repeat.next = now;
            text("Loop resumed.")
        }
        ("stop", Some(repeat)) => {
            let runs = repeat.runs;
            state.repeat = None;
            text(format!("Loop stopped after {runs} run(s)."))
        }
        _ => {
            let mut words: Vec<&str> = argument.split_whitespace().collect();
            let mut times = None;
            let mut until = None;
            let mut later = false;
            // Flags, wherever they are; `--until` takes the rest of the line.
            if let Some(at) = words.iter().position(|word| *word == "--until") {
                until = Some(words.split_off(at)[1..].join(" ")).filter(|until| !until.is_empty());
                if until.is_none() {
                    return text("Use: --until TEXT");
                }
            }
            if let Some(at) = words.iter().position(|word| *word == "--times") {
                match words
                    .get(at + 1)
                    .and_then(|count| count.parse::<u32>().ok())
                {
                    Some(count) if count > 0 => {
                        times = Some(count);
                        words.drain(at..=at + 1);
                    }
                    _ => return text("Use: --times N"),
                }
            }
            words.retain(|word| match *word {
                "--later" => {
                    later = true;
                    false
                }
                "--forever" => false,
                _ => true,
            });
            let every = match words.first().and_then(|word| parse_interval(word)) {
                Some(every) => {
                    words.remove(0);
                    every
                }
                None => Duration::from_secs(600),
            };
            let prompt = words.join(" ");
            if prompt.is_empty() {
                return text("Use: /loop [EVERY] PROMPT [--times N] [--until TEXT] [--later]");
            }
            state.repeat = Some(Repeat {
                prompt,
                every,
                next: if later { now + every } else { now },
                runs: 0,
                times,
                until,
                paused: false,
            });
            text(format!(
                "Loop set: every {}{}. /loop status shows it; /loop stop ends it.",
                spoken(every),
                times
                    .map(|times| format!(", {times} time(s)"))
                    .unwrap_or_default()
            ))
        }
    }
}

/// Run `prompt` on `thread` to the end without a person attached, and
/// return the final text (or the failure).
async fn run_headless(
    chat_hub: &harness_server::ConversationHub,
    thread: AgentId,
    prompt: String,
) -> Result<String, String> {
    let mut turn = chat_hub
        .start_local_turn(
            thread,
            prompt,
            TurnMode::Direct,
            ClientCapabilities::default(),
        )
        .await
        .map_err(|error| error.message)?;
    while turn.next().await.is_some() {}
    match turn.outcome() {
        Some(outcome) if outcome.stop_reason == starlings_sdk::StopReason::Completed => {
            Ok(outcome.content.clone())
        }
        Some(outcome) => Err(format!(
            "it stopped ({})",
            starlings_tui::conversation::stop_name(outcome.stop_reason)
        )),
        None => Err("the turn ended without a result".into()),
    }
}

/// Start `prompt` in a conversation of its own and report here when it ends.
pub(crate) async fn start_background(
    chat: &Chat,
    prompt: String,
    shown: String,
    side: bool,
) -> Result<u64, String> {
    let thread = new_conversation(
        &chat.kernel,
        &chat.hub,
        &chat.config,
        &chat.provider,
        chat.workspace.clone(),
    )
    .await?;
    let id = {
        let mut state = chat.session.lock();
        let id = state.next_background;
        state.next_background += 1;
        state.background.push(Background {
            id,
            prompt: shown,
            thread: Some(thread),
            started: Instant::now(),
            ended: None,
            side,
        });
        id
    };
    let (session, hub, kernel) = (
        chat.session.clone(),
        chat.hub.clone(),
        Arc::clone(&chat.kernel),
    );
    tokio::spawn(async move {
        let result = run_headless(&hub, thread, prompt).await;
        if side {
            // A side question leaves no conversation behind.
            if let Ok(conversation) = kernel.agent_conversation_id(thread).await {
                let _ = kernel.context_manager.delete_conversation(&conversation);
            }
        }
        let mut state = session.lock();
        let label = if side { "btw" } else { "bg" };
        let mut shown = Vec::new();
        match &result {
            Ok(reply) => {
                shown.push(if side {
                    format!("{label} {id}:")
                } else {
                    format!(
                        "{label} {id} finished (conversation {}; /resume {} opens it):",
                        short(thread),
                        short(thread)
                    )
                });
                let all: Vec<&str> = reply.trim().lines().collect();
                let keep = if side { 40 } else { 12 };
                shown.extend(all.iter().take(keep).map(|line| format!("  {line}")));
                if all.len() > keep {
                    shown.push(format!("  … {} more line(s)", all.len() - keep));
                }
            }
            Err(error) => shown.push(format!("{label} {id} did not finish: {error}")),
        }
        state.notices.extend(shown);
        if let Some(job) = state.background.iter_mut().find(|job| job.id == id) {
            job.ended = Some(match result {
                Ok(_) => "finished".into(),
                Err(error) => error,
            });
        }
    });
    Ok(id)
}

/// `/bg PROMPT`.
pub async fn background(chat: &mut Chat, argument: &str) -> Outcome {
    if argument.is_empty() {
        return text("Use: /bg PROMPT");
    }
    match start_background(chat, argument.to_string(), argument.to_string(), false).await {
        Ok(id) => text(format!(
            "bg {id} started in a conversation of its own; its answer is shown here when it ends. /agents lists it."
        )),
        Err(error) => text(format!("/bg: {error}")),
    }
}

/// `/btw QUESTION`: answered from a copy of what was said so far, while the
/// conversation goes on.
pub async fn side_question(chat: &mut Chat, argument: &str) -> Outcome {
    if argument.is_empty() {
        return text("Use: /btw QUESTION");
    }
    let history = recent_history(&chat.kernel, chat.thread, 30).await;
    let mut prompt = String::from(
        "Answer the question at the end from this conversation between a user and an assistant. \
         Answer briefly and do not change anything.\n\n<conversation>\n",
    );
    for (role, content) in &history {
        let content: String = content.chars().take(4_000).collect();
        prompt.push_str(&format!("{role}: {content}\n\n"));
    }
    prompt.push_str(&format!("</conversation>\n\nQuestion: {argument}"));
    match start_background(chat, prompt, argument.to_string(), true).await {
        Ok(_) => lines(Vec::new()),
        Err(error) => text(format!("/btw: {error}")),
    }
}

/// `/agents`: every agent of this process and the background work.
pub async fn agents(chat: &mut Chat) -> Outcome {
    let mut shown = Vec::new();
    let agents = chat.kernel.agent_manager.list_agents(None);
    for (prefix, agent) in
        super::overlays::tree(&agents, |id| chat.kernel.spawn_parent(id), chat.thread)
    {
        let task = chat
            .kernel
            .agent_manager
            .get_agent_task(agent.id)
            .unwrap_or_default();
        shown.push(format!(
            "  {prefix}{} {:<10} {}{}{}",
            short(agent.id),
            format!("{:?}", agent.state).to_lowercase(),
            agent.name,
            if task.is_empty() {
                String::new()
            } else {
                format!(" — {}", first_line(&task, 80))
            },
            if agent.id == chat.thread {
                " (this conversation)"
            } else if chat.kernel.is_supervised(agent.id) {
                " (sub-agent)"
            } else {
                ""
            }
        ));
    }
    let state = chat.session.lock();
    for job in &state.background {
        shown.push(format!(
            "  {} {}: {} — {}",
            if job.side { "btw" } else { "bg" },
            job.id,
            first_line(&job.prompt, 80),
            job.ended
                .clone()
                .unwrap_or_else(|| format!("running {}", spoken(job.started.elapsed())))
        ));
    }
    if let Some(goal) = &state.goal {
        shown.push(format!("  goal: {}", first_line(&goal.text, 100)));
    }
    if let Some(repeat) = &state.repeat {
        shown.push(format!(
            "  loop every {}: {}",
            spoken(repeat.every),
            first_line(&repeat.prompt, 100)
        ));
    }
    if shown.is_empty() {
        shown.push("No agents yet.".into());
    }
    drop(state);
    lines(shown)
}

/// `/processes [show ID|kill ID]` (`/ps`): the background commands the
/// agent started in this conversation's sandbox.
pub async fn processes(chat: &mut Chat, words: &[&str]) -> Outcome {
    use kernel::sandbox::SandboxManager as _;
    let manager = &chat.kernel.sandbox_manager;
    let Some(sandbox) = manager.get_sandbox_for_agent(chat.thread) else {
        return text("No background commands: this conversation has no sandbox yet.");
    };
    let reply = match words {
        [] | ["list"] => {
            manager
                .list_processes(sandbox, &serde_json::json!({}))
                .await
        }
        ["show", id] => {
            manager
                .list_processes(sandbox, &serde_json::json!({"process_id": id}))
                .await
        }
        ["kill" | "stop", id] => {
            return match manager
                .kill_process(sandbox, &serde_json::json!({"process_id": id}))
                .await
            {
                Ok(done) => text(format!(
                    "{id}: {}",
                    done["status"].as_str().unwrap_or("stopped")
                )),
                Err(error) => text(format!("/processes: {error}")),
            };
        }
        _ => return text("Use: /processes [show ID|kill ID]"),
    };
    let listing = match reply {
        Ok(listing) => listing,
        Err(error) => return text(format!("/processes: {error}")),
    };
    let processes = listing["processes"].as_array().cloned().unwrap_or_default();
    if processes.is_empty() {
        return text("No background commands.");
    }
    let detail = words.first() == Some(&"show");
    let mut shown = Vec::new();
    for process in &processes {
        let command = std::iter::once(process["command"].as_str().unwrap_or(""))
            .chain(
                process["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|arg| arg.as_str()),
            )
            .collect::<Vec<_>>()
            .join(" ");
        shown.push(format!(
            "  {} {:<8} {}",
            process["process_id"].as_str().unwrap_or("?"),
            process["status"].as_str().unwrap_or("?"),
            first_line(&command, 100)
        ));
        if detail {
            for stream in ["stdout", "stderr"] {
                let output = process[stream].as_str().unwrap_or("");
                if !output.is_empty() {
                    shown.push(format!("  {stream}:"));
                    shown.extend(output.lines().map(|line| format!("    {line}")));
                }
            }
        }
    }
    lines(shown)
}

/// `/stop`: the running turn, and this session's background work.
pub async fn stop(chat: &mut Chat) -> Outcome {
    let running: Vec<(u64, AgentId)> = {
        let mut state = chat.session.lock();
        state.queue.clear();
        if let Some(goal) = state.goal.as_mut() {
            goal.paused = true;
        }
        if let Some(repeat) = state.repeat.as_mut() {
            repeat.paused = true;
        }
        state
            .background
            .iter()
            .filter(|job| job.ended.is_none())
            .filter_map(|job| job.thread.map(|thread| (job.id, thread)))
            .collect()
    };
    let mut stopped = 0;
    for (_, thread) in &running {
        if let Ok(info) = chat.hub.thread(*thread).await {
            if let Some(turn) = info.turn.filter(|turn| turn.stop_reason.is_none()) {
                if chat.hub.interrupt_turn(*thread, turn.turn_id).await.is_ok() {
                    stopped += 1;
                }
            }
        }
    }
    Outcome {
        lines: vec![format!(
            "Stopped: the queue is cleared, the goal and the loop are paused, {stopped} background run(s) interrupted."
        )],
        effect: crate::commands::Effect::Client(super::ClientEffect::Stop),
    }
}

/// `/pause [REASON|off]`.
pub fn pause(chat: &mut Chat, argument: &str) -> Outcome {
    let mut state = chat.session.lock();
    match argument {
        "off" | "resume" => {
            state.paused = None;
            text("Resumed: queued prompts, the goal and loops run again.")
        }
        _ => {
            let reason = if argument.is_empty() {
                "by you"
            } else {
                argument
            };
            state.paused = Some(reason.to_string());
            text("Paused: nothing new starts by itself (queue, goal, loop, background). A running turn goes on; Esc stops it. /pause off resumes.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_parse() {
        assert_eq!(parse_interval("30s"), Some(Duration::from_secs(30)));
        assert_eq!(parse_interval("5m"), Some(Duration::from_secs(300)));
        assert_eq!(parse_interval("2h"), Some(Duration::from_secs(7_200)));
        assert_eq!(parse_interval("90"), Some(Duration::from_secs(90)));
        assert_eq!(parse_interval("0m"), None);
        assert_eq!(parse_interval("check"), None);
        assert_eq!(spoken(Duration::from_secs(5_400)), "1h30m");
    }

    #[test]
    fn the_queue_goes_first_then_the_goal_then_a_due_loop() {
        let session = Session::default();
        let now = Instant::now();
        {
            let mut state = session.lock();
            state.queue.push_back("queued".into());
            state.goal = Some(Goal {
                text: "ship it".into(),
                criteria: vec!["tests pass".into()],
                turns: 1,
                paused: false,
            });
            state.repeat = Some(Repeat {
                prompt: "check".into(),
                every: Duration::from_secs(60),
                next: now,
                runs: 0,
                times: Some(2),
                until: None,
                paused: false,
            });
        }
        let ended = TurnEnd {
            reply: "working".into(),
            stopped: false,
        };
        assert_eq!(next(&session, Some(&ended), now).as_deref(), Some("queued"));
        let goal = next(&session, Some(&ended), now).unwrap();
        assert!(
            goal.contains("Continue toward the standing goal:\nship it"),
            "{goal}"
        );
        assert!(goal.contains("- tests pass"), "{goal}");
        // A timer check never continues the goal; the loop is due.
        assert_eq!(next(&session, None, now).as_deref(), Some("check"));
        assert_eq!(next(&session, None, now), None);
        // The goal ends when the agent says so.
        let achieved = TurnEnd {
            reply: "**GOAL ACHIEVED**\nall done".into(),
            stopped: false,
        };
        assert_eq!(next(&session, Some(&achieved), now), None);
        assert!(session.lock().goal.is_none());
        assert!(session.take_notices()[0].starts_with("Goal achieved"));
        // The loop's second run is its last.
        let later = now + Duration::from_secs(61);
        assert_eq!(next(&session, None, later).as_deref(), Some("check"));
        assert_eq!(next(&session, Some(&ended), later), None);
        assert!(session.lock().repeat.is_none());
    }

    #[test]
    fn a_stopped_turn_or_a_blocked_agent_pauses_the_goal_and_a_limit_holds() {
        let session = Session::default();
        let now = Instant::now();
        let goal = |turns| Goal {
            text: "g".into(),
            criteria: Vec::new(),
            turns,
            paused: false,
        };
        session.lock().goal = Some(goal(1));
        let stopped = TurnEnd {
            reply: String::new(),
            stopped: true,
        };
        assert_eq!(next(&session, Some(&stopped), now), None);
        assert!(session.lock().goal.as_ref().unwrap().paused);
        session.lock().goal = Some(goal(1));
        let blocked = TurnEnd {
            reply: "GOAL BLOCKED: need the password".into(),
            stopped: false,
        };
        assert_eq!(next(&session, Some(&blocked), now), None);
        session.lock().goal = Some(goal(3));
        session.lock().settings.goal_max_turns = 3;
        let going = TurnEnd {
            reply: "more".into(),
            stopped: false,
        };
        assert_eq!(next(&session, Some(&going), now), None);
        assert!(session
            .take_notices()
            .iter()
            .any(|notice| notice.contains("chat.goal_max_turns")));
        // Paused work waits.
        session.lock().queue.push_back("later".into());
        session.lock().paused = Some("lunch".into());
        assert_eq!(next(&session, None, now), None);
        session.lock().paused = None;
        assert_eq!(next(&session, None, now).as_deref(), Some("later"));
    }
}
