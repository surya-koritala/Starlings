//! Commands that show or export: the transcript, the context window, usage,
//! the configuration, the workspace's changes and what was learnt.

use std::path::PathBuf;

use kernel::connector::StandardMessage;
use starlings_tui::chat::{compact_number, dollars, truncate};

use super::{client, host, lines, short, text, ClientEffect};
use crate::commands::{Chat, Outcome};

/// The agent KV key a conversation's title is kept under.
const TITLE_KEY: &str = "chat:title";
/// Most lines of a diff or a listing shown in the chat.
const SHOWN_LINES: usize = 400;

/// The title `/title` gave `thread`.
pub fn title_of(kernel: &kernel::AgentKernelImpl, thread: kernel::AgentId) -> Option<String> {
    kernel
        .context_manager
        .kv_get(thread, TITLE_KEY)
        .ok()
        .flatten()
        .filter(|title| !title.trim().is_empty())
}

async fn messages(chat: &Chat) -> Result<Vec<StandardMessage>, String> {
    let conversation = chat
        .kernel
        .agent_conversation_id(chat.thread)
        .await
        .map_err(|error| error.to_string())?;
    chat.kernel
        .context_manager
        .load_conversation(&conversation)
        .map_err(|error| error.to_string())
}

/// What a person and the agent said: user and assistant messages with text.
fn spoken(messages: Vec<StandardMessage>) -> Vec<StandardMessage> {
    messages
        .into_iter()
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .filter(|message| !message.content.trim().is_empty())
        .collect()
}

fn cap(mut shown: Vec<String>, what: &str) -> Vec<String> {
    if shown.len() > SHOWN_LINES {
        let more = shown.len() - SHOWN_LINES;
        shown.truncate(SHOWN_LINES);
        shown.push(format!("… {more} more line(s) of {what}"));
    }
    shown
}

/// `/history [N|all]`.
pub async fn history(chat: &mut Chat, words: &[&str]) -> Outcome {
    let limit = match words {
        [] => 20,
        ["all"] => usize::MAX,
        [count] => match count.parse::<usize>() {
            Ok(count) if count > 0 => count,
            _ => return text("Use: /history [N|all]"),
        },
        _ => return text("Use: /history [N|all]"),
    };
    let all = match messages(chat).await {
        Ok(all) => spoken(all),
        Err(error) => return text(format!("/history: {error}")),
    };
    if all.is_empty() {
        return text("Nothing has been said in this conversation yet.");
    }
    let skipped = all.len().saturating_sub(limit);
    let mut shown = Vec::new();
    if skipped > 0 {
        shown.push(format!(
            "({skipped} earlier message(s); /history all shows them)"
        ));
    }
    for message in all.iter().skip(skipped) {
        let mut rows = message.content.trim_end().lines();
        let (mark, indent) = if message.role == "user" {
            ("›", "  ")
        } else {
            ("●", "  ")
        };
        shown.push(String::new());
        shown.push(format!("{mark} {}", rows.next().unwrap_or("")));
        shown.extend(rows.map(|row| format!("{indent}{row}")));
    }
    lines(cap(shown, "the conversation (/save exports all of it)"))
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The conversation as `format` (`md`, `json` or `html`).
fn export(chat: &Chat, all: &[StandardMessage], format: &str, redact: bool) -> String {
    let clean = |content: &str| {
        if redact {
            kernel::receipt::redacted_preview(content)
        } else {
            content.to_string()
        }
    };
    let title = title_of(&chat.kernel, chat.thread)
        .unwrap_or_else(|| format!("Conversation {}", short(chat.thread)));
    match format {
        "json" => serde_json::to_string_pretty(&serde_json::json!({
            "conversation": chat.thread.to_string(),
            "title": title,
            "model": chat.model,
            "provider": chat.provider,
            "exported_at": chrono::Utc::now().to_rfc3339(),
            "redacted": redact,
            "messages": all
                .iter()
                .map(|message| serde_json::json!({
                    "role": message.role,
                    "content": clean(&message.content),
                }))
                .collect::<Vec<_>>(),
        }))
        .unwrap_or_default(),
        "html" => {
            let mut out = format!(
                "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{}</title>\n\
                 <style>body{{font:16px/1.5 system-ui,sans-serif;max-width:50rem;margin:2rem auto;padding:0 1rem}}\
                 .user{{font-weight:600}}pre{{white-space:pre-wrap;margin:.25rem 0 1.25rem}}</style></head><body>\n<h1>{}</h1>\n",
                html_escape(&title),
                html_escape(&title)
            );
            for message in all {
                out.push_str(&format!(
                    "<div class=\"{role}\">{who}</div>\n<pre>{}</pre>\n",
                    html_escape(&clean(&message.content)),
                    role = if message.role == "user" {
                        "user"
                    } else {
                        "assistant"
                    },
                    who = if message.role == "user" {
                        "You"
                    } else {
                        "Starlings"
                    },
                ));
            }
            out.push_str("</body></html>\n");
            out
        }
        _ => {
            let mut out = format!("# {title}\n\nModel: {} ({})\n", chat.model, chat.provider);
            for message in all {
                out.push_str(&format!(
                    "\n## {}\n\n{}\n",
                    if message.role == "user" {
                        "You"
                    } else {
                        "Starlings"
                    },
                    clean(&message.content).trim_end()
                ));
            }
            out
        }
    }
}

/// `/save [md|json|html] [FILE] [redact]`.
pub async fn save(chat: &mut Chat, words: &[&str]) -> Outcome {
    let mut format = "md";
    let mut file = None;
    let mut redact = false;
    for word in words {
        match *word {
            "md" | "markdown" => format = "md",
            "json" => format = "json",
            "html" => format = "html",
            "redact" | "--redact" => redact = true,
            other if file.is_none() && !other.starts_with('-') => file = Some(other),
            _ => return text("Use: /save [md|json|html] [FILE] [redact]"),
        }
    }
    let all = match messages(chat).await {
        Ok(all) => spoken(all),
        Err(error) => return text(format!("/save: {error}")),
    };
    if all.is_empty() {
        return text("Nothing to save yet.");
    }
    let directory = chat
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let path = match file {
        Some(file) => {
            let file = PathBuf::from(file);
            if file.is_absolute() {
                file
            } else {
                directory.join(file)
            }
        }
        None => directory.join(format!(
            "starlings-{}-{}.{format}",
            short(chat.thread),
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        )),
    };
    match std::fs::write(&path, export(chat, &all, format, redact)) {
        Ok(()) => text(format!(
            "Saved {} message(s) to {}{}.",
            all.len(),
            path.display(),
            if redact { " (secrets masked)" } else { "" }
        )),
        Err(error) => text(format!("/save: cannot write {}: {error}", path.display())),
    }
}

/// `/title [TEXT]`.
pub fn title(chat: &mut Chat, argument: &str) -> Outcome {
    if argument.is_empty() {
        return text(match title_of(&chat.kernel, chat.thread) {
            Some(title) => format!("Title: {title}"),
            None => "This conversation has no title; /title TEXT gives it one.".into(),
        });
    }
    let title: String = argument.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = truncate(&title, 120);
    match chat
        .kernel
        .context_manager
        .kv_put(chat.thread, TITLE_KEY, &title)
    {
        Ok(()) => text(format!("Title: {title}")),
        Err(error) => text(format!("/title: {error}")),
    }
}

/// `/copy [N]`: the Nth last answer.
pub async fn copy(chat: &mut Chat, words: &[&str]) -> Outcome {
    let back = match words {
        [] => 1,
        [number] => match number.parse::<usize>() {
            Ok(number) if number > 0 => number,
            _ => return text("Use: /copy [N]"),
        },
        _ => return text("Use: /copy [N]"),
    };
    let all = match messages(chat).await {
        Ok(all) => spoken(all),
        Err(error) => return text(format!("/copy: {error}")),
    };
    let Some(answer) = all
        .iter()
        .rev()
        .filter(|message| message.role == "assistant")
        .nth(back - 1)
    else {
        return text("There is no such answer to copy.");
    };
    let answer = answer.content.trim().to_string();
    client(
        vec![format!("Copied {} character(s).", answer.chars().count())],
        ClientEffect::Copy(answer),
    )
}

fn gauge(used: u64, of: u64) -> String {
    let filled = ((used.saturating_mul(20)) / of.max(1)).min(20) as usize;
    format!("{}{}", "▰".repeat(filled), "▱".repeat(20 - filled))
}

/// `/context`: what fills the window, by kind.
pub async fn context(chat: &mut Chat) -> Outcome {
    let per_token = u64::from(chat.config.provider.context_bytes_per_token.max(1));
    let all = messages(chat).await.unwrap_or_default();
    let mut kinds: Vec<(&str, usize, u64)> = vec![
        ("your messages", 0, 0),
        ("the agent's messages", 0, 0),
        ("tool calls", 0, 0),
        ("tool results", 0, 0),
        ("system and summaries", 0, 0),
    ];
    for message in &all {
        let calls: u64 = message
            .tool_calls
            .as_ref()
            .map(|calls| serde_json::to_string(calls).map_or(0, |text| text.len() as u64))
            .unwrap_or(0);
        let index = match message.role.as_str() {
            "user" => 0,
            "assistant" => 1,
            "tool" => 3,
            _ => 4,
        };
        kinds[index].1 += 1;
        kinds[index].2 += message.content.len() as u64;
        if calls > 0 {
            kinds[2].1 += message.tool_calls.as_ref().map_or(0, Vec::len);
            kinds[2].2 += calls;
        }
    }
    let prompt = chat.kernel.default_system_prompt();
    let tools = chat
        .kernel
        .agent_offered_tool_names(chat.thread)
        .await
        .map_or(0, |tools| tools.len());
    let mut shown = Vec::new();
    match chat.kernel.context_usage(chat.thread) {
        Some(usage) if usage.prompt_tokens > 0 => {
            let used = u64::from(usage.prompt_tokens);
            match usage.context_window {
                Some(window) if window > 0 => shown.push(format!(
                    "  {} {} of {} tokens ({}%) in the last request",
                    gauge(used, u64::from(window)),
                    compact_number(used),
                    compact_number(u64::from(window)),
                    used * 100 / u64::from(window)
                )),
                _ => shown.push(format!(
                    "  {} tokens in the last request (the model's window is not known)",
                    compact_number(used)
                )),
            }
            if usage.budget_tokens > 0 {
                shown.push(format!(
                    "  older messages are paged out past an estimated {} tokens",
                    compact_number(u64::from(usage.budget_tokens))
                ));
            }
        }
        _ => shown.push("  no request yet in this session; the sizes below are estimates".into()),
    }
    let total: u64 = kinds.iter().map(|(_, _, bytes)| bytes).sum::<u64>().max(1);
    shown.push(format!(
        "  {:<22} {:>6}  {:>9}  share",
        "in the conversation", "count", "~tokens"
    ));
    for (name, count, bytes) in &kinds {
        if *count == 0 {
            continue;
        }
        shown.push(format!(
            "  {name:<22} {count:>6}  {:>9}  {:>3}%",
            compact_number(bytes / per_token),
            bytes * 100 / total
        ));
    }
    shown.push(format!(
        "  {:<22} {:>6}  {:>9}",
        "system prompt",
        1,
        compact_number(prompt.len() as u64 / per_token)
    ));
    shown.push(format!(
        "  {:<22} {tools:>6}  (their definitions go with every request)",
        "tools offered"
    ));
    if let Ok(stats) = chat.kernel.context_pressure_stats(chat.thread) {
        if stats.spill_count > 0 || stats.evicted_messages > 0 {
            shown.push(format!(
                "  paged out so far: {} message(s) in {} compaction(s); {} kept on disk ({} bytes)",
                stats.evicted_messages,
                stats.spill_count,
                stats.stored_spills,
                stats.stored_spill_bytes
            ));
        }
    }
    shown.push(
        "  /compress summarises older messages now; /compress --preview shows what it would take"
            .into(),
    );
    lines(shown)
}

/// `/usage`: tokens and cost (`/cost`), then the rate limits.
pub fn usage(chat: &mut Chat) -> Outcome {
    let mut shown = chat.cost().lines;
    let stats = chat.kernel.rate_limiter.stats();
    let limit = |used: u64, limit: u64, what: &str| {
        if limit == 0 {
            format!("{used} {what} (no limit)")
        } else {
            format!("{used} of {limit} {what}")
        }
    };
    shown.push(format!(
        "  rate limits this minute: {}, {}, {} of {} concurrent requests free",
        limit(
            stats.requests_this_minute,
            u64::from(stats.rpm_limit),
            "requests"
        ),
        limit(stats.tokens_this_minute, stats.tpm_limit, "tokens"),
        stats.concurrent_available,
        stats.max_concurrent
    ));
    if stats.denied_provider_requests > 0 {
        shown.push(format!(
            "  {} request(s) waited or were refused for the limits",
            stats.denied_provider_requests
        ));
    }
    lines(shown)
}

/// `/insights [DAYS]`.
pub fn insights(chat: &mut Chat, words: &[&str]) -> Outcome {
    let days = match words {
        [] => 7,
        [days] => match days.parse::<i64>() {
            Ok(days) if (1..=3650).contains(&days) => days,
            _ => return text("Use: /insights [DAYS]"),
        },
        _ => return text("Use: /insights [DAYS]"),
    };
    let since = (chrono::Utc::now() - chrono::Duration::days(days)).to_rfc3339();
    let rows = chat.kernel.context_manager.usage_by_day(&since);
    if rows.is_empty() {
        return text(format!("No usage in the last {days} day(s)."));
    }
    let mut shown = vec![format!(
        "Usage of the last {days} day(s), every conversation:"
    )];
    let mut by_day: Vec<(String, u64, u64, f64)> = Vec::new();
    let mut by_model: std::collections::BTreeMap<
        String,
        (u64, u64, Vec<kernel::context::ModelUsageTotal>),
    > = Default::default();
    for (day, row) in &rows {
        match by_day.last_mut().filter(|(last, ..)| last == day) {
            Some(entry) => {
                entry.1 += row.turns;
                entry.2 += row.tokens;
                entry.3 += row.cost_usd;
            }
            None => by_day.push((day.clone(), row.turns, row.tokens, row.cost_usd)),
        }
        let name = if row.model.is_empty() {
            row.provider.clone()
        } else {
            row.model.clone()
        };
        let entry = by_model.entry(name).or_default();
        entry.0 += row.turns;
        entry.1 += row.tokens;
        entry.2.push(row.clone());
    }
    let most = by_day
        .iter()
        .map(|(_, _, tokens, _)| *tokens)
        .max()
        .unwrap_or(1)
        .max(1);
    for (day, turns, tokens, _) in &by_day {
        let bar = "█".repeat(((tokens * 24) / most).max(1) as usize);
        shown.push(format!(
            "  {day}  {bar:<24}  {:>7} tokens  {turns} turn(s)",
            compact_number(*tokens)
        ));
    }
    shown.push("By model:".into());
    let mut models: Vec<_> = by_model.into_iter().collect();
    models.sort_by_key(|(_, (_, tokens, _))| std::cmp::Reverse(*tokens));
    for (name, (turns, tokens, usage)) in &models {
        let cost = crate::pricing::cost(usage)
            .map(|(usd, estimated)| {
                format!("  {}{}", if estimated { "≈" } else { "" }, dollars(usd))
            })
            .unwrap_or_default();
        shown.push(format!(
            "  {name:<28} {:>7} tokens  {turns} turn(s){cost}",
            compact_number(*tokens)
        ));
    }
    let turns: u64 = by_day.iter().map(|(_, turns, ..)| turns).sum();
    let tokens: u64 = by_day.iter().map(|(_, _, tokens, _)| tokens).sum();
    shown.push(format!(
        "  total {} tokens in {turns} turn(s) on {} day(s)",
        compact_number(tokens),
        by_day.len()
    ));
    lines(shown)
}

/// `/debug`: what a bug report needs, and nothing that was said.
pub async fn debug(chat: &mut Chat) -> Outcome {
    let settings = chat.session.settings();
    let changed: Vec<String> = settings.table().keys().cloned().collect();
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| "-".into());
    let conversations = chat.kernel.context_manager.list_conversations().len();
    let mcp = chat.kernel.mcp().status().await;
    let skills = chat
        .hub
        .thread_skills(chat.thread)
        .await
        .map_or(0, |skills| skills.len());
    let (background, queued, uptime) = {
        let state = chat.session.lock();
        (
            state.background.len(),
            state.queue.len(),
            state.started.elapsed().as_secs(),
        )
    };
    let messages = messages(chat).await.map_or(0, |all| all.len());
    lines(vec![
        "Debug report (no message text, no keys, no file contents):".into(),
        format!("  starlings      {}", env!("CARGO_PKG_VERSION")),
        format!("  system         {} {}", std::env::consts::OS, std::env::consts::ARCH),
        format!(
            "  terminal       TERM={} TERM_PROGRAM={} COLORTERM={}",
            var("TERM"),
            var("TERM_PROGRAM"),
            var("COLORTERM")
        ),
        format!("  provider       {} / {}", chat.provider, chat.model),
        format!(
            "  mode           {}{}",
            if chat.orchestrated { "orchestrated" } else { "direct" },
            if chat.dry_run { ", dry run" } else { "" }
        ),
        format!("  profile        {}", chat.config.permission_profile),
        format!("  conversation   {} ({messages} message(s))", chat.thread),
        format!("  conversations  {conversations} saved"),
        format!(
            "  mcp servers    {} ({} running, {} with an error)",
            mcp.len(),
            mcp.iter().filter(|server| server.running).count(),
            mcp.iter().filter(|server| server.last_error.is_some()).count()
        ),
        format!("  skills         {skills}"),
        format!(
            "  session        up {uptime}s, {queued} queued, {background} background run(s), {} review(s) running",
            chat.kernel.background_reviews_running()
        ),
        format!(
            "  [chat] changed {}",
            if changed.is_empty() { "nothing".to_string() } else { changed.join(", ") }
        ),
        "`starlings doctor` checks the configuration and the provider.".into(),
    ])
}

/// `/whoami`.
pub fn whoami(chat: &mut Chat) -> Outcome {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "the local user".into());
    let approvals = chat.hub.approvals().mode();
    lines(vec![
        format!("You are {user}, the local operator of this session."),
        "  commands     every slash command (this is your own machine)".into(),
        format!(
            "  the agent    permission profile `{}`; the syscall gate decides each tool call",
            chat.config.permission_profile
        ),
        format!("  approvals    {approvals} (/approvals changes it)"),
    ])
}

/// `/config [path | set chat.KEY VALUE]`.
pub fn config(chat: &mut Chat, argument: &str) -> Outcome {
    let path = chat.session.lock().config_path.clone();
    let mut words = argument.split_whitespace();
    match words.next() {
        None | Some("show") => {
            let settings = chat.session.settings();
            let mut shown = vec![
                format!(
                    "  file           {}",
                    path.map_or_else(
                        || "none (settings last for this session)".into(),
                        |path| path.display().to_string()
                    )
                ),
                format!("  provider       {}", chat.config.llm_provider),
                format!(
                    "  model          {}",
                    crate::commands::configured_model(&chat.config)
                ),
                format!("  profile        {}", chat.config.permission_profile),
                format!("  data           {}", chat.config.data_dir.display()),
                format!("  mcp servers    {}", chat.config.mcp.servers.len()),
            ];
            let table = settings.table();
            if table.is_empty() {
                shown.push("  [chat]         all defaults".into());
            } else {
                shown.push("  [chat]".into());
                let rendered = toml::to_string(&table).unwrap_or_default();
                shown.extend(rendered.lines().map(|line| format!("    {line}")));
            }
            shown.push("  /config set chat.KEY VALUE changes a [chat] setting and saves it; docs/CHAT.md lists them".into());
            lines(shown)
        }
        Some("path") => text(path.map_or_else(
            || "This session has no configuration file.".to_string(),
            |path| path.display().to_string(),
        )),
        Some("set") => {
            let Some(key) = words.next().and_then(|key| key.strip_prefix("chat.")) else {
                return text("Use: /config set chat.KEY VALUE (other settings: edit the file, then /reload config)");
            };
            let value = words.collect::<Vec<_>>().join(" ");
            if value.is_empty() {
                return text("Use: /config set chat.KEY VALUE");
            }
            let result = chat.session.lock().settings.set(key, &value);
            match result {
                Ok(()) => text(format!("chat.{key} = {value}.{}", chat.session.keep(true))),
                Err(error) => text(error),
            }
        }
        _ => text("Use: /config [path | set chat.KEY VALUE]"),
    }
}

/// `/diff [staged|all|session] [--stat] [PATH…]`.
pub async fn diff(chat: &mut Chat, words: &[&str]) -> Outcome {
    let mut args: Vec<String> = vec!["--no-pager".into(), "diff".into(), "--no-color".into()];
    let mut paths: Vec<String> = Vec::new();
    let mut session = false;
    for (index, word) in words.iter().enumerate() {
        match *word {
            "staged" | "--staged" if index == 0 => args.push("--cached".into()),
            "all" if index == 0 => args.push("HEAD".into()),
            "session" if index == 0 => session = true,
            "--stat" => args.push("--stat".into()),
            flag if flag.starts_with('-') => {
                return text("Use: /diff [staged|all|session] [--stat] [PATH…]")
            }
            path => paths.push(path.to_string()),
        }
    }
    if session {
        // What this conversation's tool calls changed.
        let Ok(conversation) = chat.kernel.agent_conversation_id(chat.thread).await else {
            return text("/diff: this conversation has no history yet.");
        };
        let mut changed: Vec<String> = chat
            .kernel
            .list_checkpoints(chat.thread, Some(&conversation))
            .into_iter()
            .flat_map(|checkpoint| checkpoint.paths)
            .collect();
        changed.sort();
        changed.dedup();
        if changed.is_empty() {
            return text("This conversation has changed no files.");
        }
        args.push("HEAD".into());
        paths.extend(changed);
    }
    if !paths.is_empty() {
        args.push("--".into());
        args.extend(paths);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match host::git(chat.workspace.as_deref(), &args).await {
        Ok(ran) if ran.output.is_empty() && ran.ok() => text("No changes."),
        Ok(ran) => lines(cap(
            ran.output.lines().map(str::to_string).collect(),
            "the diff",
        )),
        Err(error) => text(format!("/diff: {error}")),
    }
}

/// `/worktree [list | new [NAME] | prune [--dry-run]]`.
pub async fn worktree(chat: &mut Chat, words: &[&str]) -> Outcome {
    let cwd = chat.workspace.clone();
    let git = |args: Vec<String>| {
        let cwd = cwd.clone();
        async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            match host::git(cwd.as_deref(), &args).await {
                Ok(ran) => ran.output.lines().map(str::to_string).collect::<Vec<_>>(),
                Err(error) => vec![format!("/worktree: {error}")],
            }
        }
    };
    match words {
        [] | ["list"] => lines(git(vec!["worktree".into(), "list".into()]).await),
        ["new"] | ["new", _] => {
            let name = match words.get(1) {
                Some(name)
                    if !name.is_empty()
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                        && !name.starts_with(['-', '.']) =>
                {
                    name.to_string()
                }
                Some(_) => return text("A worktree name is letters, digits, -, _ and ."),
                None => format!("side-{}", chrono::Local::now().format("%m%d-%H%M%S")),
            };
            let Some(root) = cwd.clone() else {
                return text("/worktree: this session has no workspace.");
            };
            let path = root.join(".starlings").join("worktrees").join(&name);
            let mut shown = git(vec![
                "worktree".into(),
                "add".into(),
                "-b".into(),
                format!("starlings/{name}"),
                path.display().to_string(),
            ])
            .await;
            if path.is_dir() {
                shown.push(format!(
                    "Worktree {name} is at {} on branch starlings/{name}. Start a session there with: cd {} && starlings",
                    path.display(),
                    path.display()
                ));
            }
            lines(shown)
        }
        ["prune"] => lines({
            let mut shown = git(vec!["worktree".into(), "prune".into(), "-v".into()]).await;
            if shown.is_empty() {
                shown.push("Nothing to prune.".into());
            }
            shown
        }),
        ["prune", "--dry-run"] => lines({
            let mut shown = git(vec![
                "worktree".into(),
                "prune".into(),
                "-n".into(),
                "-v".into(),
            ])
            .await;
            if shown.is_empty() {
                shown.push("Nothing to prune.".into());
            }
            shown
        }),
        _ => text("Use: /worktree [list | new [NAME] | prune [--dry-run]]"),
    }
}

/// `/journey [list | delete ID | edit ID TEXT]`: what was learnt, oldest
/// first: memory entries and the skills the agent wrote.
pub async fn journey(chat: &mut Chat, argument: &str) -> Outcome {
    let mut words = argument.split_whitespace();
    let entries = match crate::memory_cmd::entries(&chat.kernel, chat.thread) {
        Ok(entries) => entries,
        Err(error) => return text(format!("/journey: {error}")),
    };
    let find = |id: &str| {
        let matching: Vec<_> = entries
            .iter()
            .filter(|entry| {
                id.len() >= 4 && entry.id.replace('-', "").starts_with(&id.replace('-', ""))
            })
            .collect();
        match matching.as_slice() {
            [entry] => Ok((*entry).clone()),
            [] => Err(format!("no entry {id}; /journey lists them")),
            _ => Err(format!(
                "{id} matches several entries; give more characters"
            )),
        }
    };
    match (words.next(), words.next()) {
        (None | Some("list"), None) => {
            let mut steps: Vec<(String, String)> = entries
                .iter()
                .map(|entry| {
                    (
                        entry.updated_at.clone(),
                        format!(
                            "  {}  {}  memory {:<8} {}{}",
                            entry.updated_at.get(..10).unwrap_or(""),
                            entry.short_id,
                            entry.section,
                            truncate(
                                &entry
                                    .content
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" "),
                                90
                            ),
                            if entry.pinned { "  (pinned)" } else { "" }
                        ),
                    )
                })
                .collect();
            steps.sort();
            let mut shown: Vec<String> = steps.into_iter().map(|(_, line)| line).collect();
            if let Ok(skills) = chat.hub.thread_skills(chat.thread).await {
                for skill in skills.iter().filter(|skill| {
                    matches!(skill.source, kernel::skills::SkillSource::AgentAuthored)
                }) {
                    shown.push(format!(
                        "  skill {} {} — {}",
                        skill.name,
                        skill.version,
                        truncate(&skill.description, 90)
                    ));
                }
            }
            if shown.is_empty() {
                return text("Nothing learnt yet. Memory and skills are written as you work; /refine does it now.");
            }
            shown.push("/journey delete ID · /journey edit ID TEXT · /memory show ID".into());
            lines(shown)
        }
        (Some("delete" | "forget"), Some(id)) => text(
            crate::memory_cmd::run(&chat.kernel, chat.thread, &format!("/memory forget {id}"))
                .await,
        ),
        (Some("edit"), Some(id)) => {
            let replacement = words.collect::<Vec<_>>().join(" ");
            if replacement.is_empty() {
                return text("Use: /journey edit ID NEW TEXT");
            }
            let entry = match find(id) {
                Ok(entry) => entry,
                Err(error) => return text(format!("/journey: {error}")),
            };
            let Ok(fact) = entry.id.parse::<uuid::Uuid>() else {
                return text("/journey: the entry's id cannot be read.");
            };
            match chat
                .kernel
                .context_manager
                .update_fact(chat.thread, fact, &replacement)
            {
                Ok(true) => text(format!(
                    "Entry {} now reads: {replacement} (the earlier text is kept in its history; /memory pin {} trusts it).",
                    entry.short_id, entry.short_id
                )),
                Ok(false) => text("/journey: that entry does not belong to this conversation's agent."),
                Err(error) => text(format!("/journey: {error}")),
            }
        }
        _ => text("Use: /journey [list | delete ID | edit ID TEXT]"),
    }
}

/// `/login [PROVIDER]`: which providers have a key in the environment or
/// the configuration, and how to add one. A key is never typed in the chat:
/// it would stay in the input history.
pub async fn login(chat: &mut Chat, words: &[&str]) -> Outcome {
    // A sign-in entry (`starlings login` lists them) runs its OAuth flow.
    let device = words.contains(&"--device");
    let words: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| *word != "--device")
        .collect();
    let words = words.as_slice();
    if let [name] = words {
        if crate::auth::entry(&chat.config, name).is_ok() {
            return lines(crate::auth::start_chat_sign_in(&chat.config, name, device).await);
        }
    }
    let has_key = |known: &crate::providers::KnownProvider| {
        chat.config
            .get_api_key(known.id)
            .is_some_and(|key| !key.is_empty())
            || known
                .key_env
                .iter()
                .any(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()))
    };
    match words {
        [] => {
            let mut shown = vec![format!(
                "In use: {} ({})",
                chat.provider,
                crate::credentials::key_source(&chat.config).map_or_else(
                    || "no key found".to_string(),
                    |source| format!("key from {source}")
                )
            )];
            if let Some(result) = crate::auth::chat_sign_in_result() {
                shown.push(format!("Last sign-in: {result}"));
            }
            if let Ok(entries) = crate::auth::entries(&chat.config) {
                let names: Vec<String> = entries
                    .iter()
                    .filter(|entry| crate::auth::refusal(&chat.config, entry).is_none())
                    .map(|entry| entry.name.clone())
                    .collect();
                shown.push(format!(
                    "Sign in with /login NAME [--device]: {}",
                    names.join(", ")
                ));
            }
            for known in crate::providers::KNOWN_PROVIDERS
                .iter()
                .filter(|known| known.listed)
            {
                shown.push(format!(
                    "  {:<18} {}",
                    known.id,
                    if has_key(known) {
                        "key found".to_string()
                    } else if known.key_optional {
                        "needs no key".to_string()
                    } else {
                        format!("no key ({})", known.key_env.join(" or "))
                    }
                ));
            }
            shown.push("Sign in with `starlings setup --provider NAME` (it asks for the key without echo and stores it); /model PROVIDER:MODEL then switches.".into());
            lines(shown)
        }
        [provider] => {
            match crate::providers::known_provider(provider) {
                Some(known) => {
                    text(format!(
                "{}: {}. Run `starlings setup --provider {}` in a terminal to enter its key{}.",
                known.name,
                if has_key(known) { "a key is set" } else { "no key is set" },
                known.id,
                if known.key_env.is_empty() {
                    String::new()
                } else {
                    format!(", or set {}", known.key_env.join(" or "))
                }
            ))
                }
                None => text(format!(
                    "There is no provider `{}`; /login lists them.",
                    provider.escape_debug()
                )),
            }
        }
        _ => text("Use: /login [NAME|PROVIDER] [--device]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_escape_and_cap() {
        assert_eq!(
            html_escape("<b a=\"1\">&"),
            "&lt;b a=&quot;1&quot;&gt;&amp;"
        );
        assert_eq!(
            gauge(50, 100),
            format!("{}{}", "▰".repeat(10), "▱".repeat(10))
        );
        assert_eq!(gauge(500, 100).chars().filter(|c| *c == '▰').count(), 20);
        let capped = cap((0..SHOWN_LINES + 5).map(|n| n.to_string()).collect(), "x");
        assert_eq!(capped.len(), SHOWN_LINES + 1);
        assert_eq!(capped.last().unwrap(), "… 5 more line(s) of x");
    }
}
