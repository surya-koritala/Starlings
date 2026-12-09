//! Commands that change what the agent does or is offered: `!command`,
//! branching and going back, compaction, tools, approvals, reasoning,
//! personalities, attachments and on-demand reviews.

use std::path::{Path, PathBuf};
use std::time::Duration;

use starlings_tui::chat::{truncate, Choice, ChoiceRun, ReasoningView};

use super::settings::Approvals;
use super::{client, host, lines, save_flag, short, text, turn, Attachment, ClientEffect};
use crate::commands::{Chat, Effect, Outcome};

/// Lines of a `!command`'s output shown in the chat.
const SHELL_LINES: usize = 200;
/// Bytes of a `!command`'s output passed on to the model.
const SHELL_CONTEXT_BYTES: usize = 16_000;

/// The personalities that come with Starlings: name, instructions.
pub const PERSONALITIES: &[(&str, &str)] = &[
    (
        "concise",
        "Answer in as few words as the question allows. No preamble, no recap.",
    ),
    (
        "friendly",
        "Be warm and encouraging, in plain everyday words.",
    ),
    (
        "teacher",
        "Explain your reasoning step by step and define each term the first time you use it.",
    ),
    (
        "formal",
        "Write in a formal, precise register, as in a technical report.",
    ),
    (
        "skeptic",
        "Question assumptions, point out risks and say plainly when something is likely wrong.",
    ),
    (
        "pirate",
        "Speak like a good-natured pirate, while staying accurate.",
    ),
];

/// `!command`: run it in the person's shell, in the workspace.
pub async fn shell(chat: &mut Chat, command: &str) -> Outcome {
    let settings = chat.session.settings();
    if !settings.shell {
        return text("!command is off (chat.shell = false).");
    }
    if command.is_empty() {
        return text("Use: !COMMAND");
    }
    let ran = match host::shell_command(
        command,
        chat.workspace.as_deref(),
        Duration::from_secs(settings.shell_timeout_secs),
    )
    .await
    {
        Ok(ran) => ran,
        Err(error) => return text(error),
    };
    let mut shown: Vec<String> = ran.output.lines().map(str::to_string).collect();
    if shown.len() > SHELL_LINES {
        let more = shown.len() - SHELL_LINES;
        shown.truncate(SHELL_LINES);
        shown.push(format!("… {more} more line(s)"));
    }
    let ending = match (ran.timed_out, ran.code) {
        (true, _) => format!(
            "stopped after {} s (chat.shell_timeout_secs)",
            settings.shell_timeout_secs
        ),
        (_, Some(0)) => String::new(),
        (_, Some(code)) => format!("exit status {code}"),
        (_, None) => "ended by a signal".to_string(),
    };
    if !ending.is_empty() {
        shown.push(format!("[{ending}]"));
    }
    if shown.is_empty() {
        shown.push("(no output)".into());
    }
    // The agent sees what you ran, with your next message.
    let mut output = ran.output;
    if output.len() > SHELL_CONTEXT_BYTES {
        let mut cut = SHELL_CONTEXT_BYTES;
        while !output.is_char_boundary(cut) {
            cut -= 1;
        }
        output.truncate(cut);
        output.push_str("\n… (cut)");
    }
    chat.session.lock().shell_context.push(format!(
        "I ran `{command}` in the workspace{}:\n```\n{output}\n```",
        if ending.is_empty() {
            String::new()
        } else {
            format!(" ({ending})")
        }
    ));
    lines(shown)
}

/// The `!command` output since the last message, put before `input`.
pub fn with_shell_context(session: &super::Session, input: &str) -> String {
    let ran = std::mem::take(&mut session.lock().shell_context);
    if ran.is_empty() || input.trim().is_empty() {
        return input.to_string();
    }
    format!("{}\n\n{input}", ran.join("\n\n"))
}

/// `/branch [TITLE]`: a copy of this conversation, continued in.
pub async fn branch(chat: &mut Chat, argument: &str) -> Outcome {
    let title = (!argument.is_empty()).then(|| argument.to_string());
    let from = chat.thread;
    let forked = match chat.hub.fork_thread(from, title.clone()).await {
        Ok(forked) => forked,
        Err(error) => return text(format!("/branch: {}", error.message)),
    };
    let Ok(thread) = forked.thread_id.parse::<kernel::AgentId>() else {
        return text("/branch: the new conversation has no readable id.");
    };
    let mut outcome = chat.switch_to(thread).await;
    if chat.thread == thread {
        if let Some(title) = title {
            let _ = chat
                .kernel
                .context_manager
                .kv_put(thread, "chat:title", &title);
        }
        outcome.lines = vec![format!(
            "Branched: you are now in {}, a copy of {}. /resume {} goes back.",
            short(thread),
            short(from),
            short(from)
        )];
    }
    outcome
}

async fn prompts(chat: &Chat) -> Vec<String> {
    let Ok(conversation) = chat.kernel.agent_conversation_id(chat.thread).await else {
        return Vec::new();
    };
    chat.kernel
        .context_manager
        .load_conversation(&conversation)
        .unwrap_or_default()
        .into_iter()
        .filter(|message| message.role == "user" && !message.content.trim().is_empty())
        .map(|message| message.content)
        .collect()
}

/// `/rewind browse` and `/rewind prompt N [--fork]`: back to an earlier
/// prompt, which goes into the input to edit and send again. Files are not
/// touched (`/rewind ID --files` does that).
pub async fn rewind(chat: &mut Chat, words: &[&str]) -> Outcome {
    let said = prompts(chat).await;
    match words {
        ["browse"] => {
            if said.is_empty() {
                return text("There is no earlier prompt to go back to.");
            }
            let items = said
                .iter()
                .rev()
                .enumerate()
                .map(|(back, prompt)| Choice {
                    label: truncate(prompt.lines().next().unwrap_or(""), 120),
                    detail: match back {
                        0 => "the last prompt".to_string(),
                        back => format!("{} prompts back", back + 1),
                    },
                    key: String::new(),
                    run: ChoiceRun::Command(format!("/rewind prompt {}", back + 1)),
                })
                .collect();
            client(
                Vec::new(),
                ClientEffect::Choose {
                    title:
                        "Go back to a prompt (it returns to the input; later messages are dropped)"
                            .into(),
                    items,
                },
            )
        }
        ["prompt", rest @ ..] => {
            let fork = rest.contains(&"--fork");
            let numbers: Vec<&&str> = rest.iter().filter(|word| **word != "--fork").collect();
            let back = match numbers.as_slice() {
                [] => 1,
                [number] => match number.parse::<usize>() {
                    Ok(number) if number > 0 => number,
                    _ => return text("Use: /rewind prompt N [--fork]"),
                },
                _ => return text("Use: /rewind prompt N [--fork]"),
            };
            if back > said.len() {
                return text(format!(
                    "This conversation has {} prompt(s); /rewind browse lists them.",
                    said.len()
                ));
            }
            let mut switched = None;
            if fork {
                let from = chat.thread;
                let outcome = branch(chat, "").await;
                if chat.thread == from {
                    return outcome;
                }
                switched = Some(from);
            }
            let mut prompt = String::new();
            for _ in 0..back {
                // Each step forks the conversation, so its id is read again.
                let conversation = match chat.kernel.agent_conversation_id(chat.thread).await {
                    Ok(conversation) => conversation,
                    Err(error) => return text(format!("/rewind: {error}")),
                };
                match chat
                    .kernel
                    .rewind_last_exchange(chat.thread, &conversation)
                    .await
                {
                    Ok((_, input)) => prompt = input,
                    Err(error) => return text(format!("/rewind: {error}")),
                }
            }
            chat.session.lock().draft = Some(prompt);
            let said = format!(
                "Went back {back} prompt(s){}. It is in the input: edit it and press Enter.",
                switched
                    .map(|from| format!(" in a copy; /resume {} has the original", short(from)))
                    .unwrap_or_default()
            );
            match switched {
                Some(_) => Outcome {
                    lines: vec![said],
                    effect: Effect::Switched {
                        history: crate::commands::recent_history(&chat.kernel, chat.thread, 12)
                            .await,
                        new: false,
                    },
                },
                None => text(said),
            }
        }
        _ => text("Use: /rewind browse | /rewind prompt N [--fork]"),
    }
}

/// `/compress here [N] [FOCUS]` and `--preview`: keep the newest N
/// exchanges; show what a compaction would take.
pub async fn compress(chat: &mut Chat, words: &[&str]) -> Outcome {
    let mut words: Vec<&str> = words.to_vec();
    let preview = words
        .iter()
        .any(|word| matches!(*word, "--preview" | "--dry-run"));
    words.retain(|word| !matches!(*word, "--preview" | "--dry-run"));
    let mut keep = 1;
    if words.first() == Some(&"here") {
        words.remove(0);
        keep = match words.first().and_then(|word| word.parse::<usize>().ok()) {
            Some(count) if count > 0 => {
                words.remove(0);
                count
            }
            _ => 3,
        };
    }
    let focus = (!words.is_empty()).then(|| words.join(" "));
    if preview {
        return text(match chat.kernel.compaction_preview(chat.thread, keep) {
            Some((0, _)) => format!(
                "Nothing to summarise: the conversation is no longer than the {keep} exchange(s) kept."
            ),
            Some((messages, tokens)) => format!(
                "A compaction now would summarise {messages} message(s) (about {tokens} tokens) and keep the newest {keep} exchange(s) as they are. Nothing was changed."
            ),
            None => "No preview yet: the agent has not run in this session, or a turn is running.".to_string(),
        });
    }
    match chat
        .kernel
        .compact_conversation_keeping(chat.thread, focus.as_deref(), keep)
        .await
    {
        Ok(report) => text(format!(
            "{}; the newest {keep} exchange(s) were kept as they are.",
            match report.outcome {
                kernel::execution::CompactionOutcome::Summarized =>
                    format!("Summarised {} message(s)", report.messages),
                kernel::execution::CompactionOutcome::Fallback => format!(
                    "Paged out {} message(s) without a summary ({})",
                    report.messages,
                    report
                        .fallback_reason
                        .as_deref()
                        .unwrap_or("the summary call failed")
                ),
                kernel::execution::CompactionOutcome::Nothing => "Nothing to summarise".to_string(),
            }
        )),
        Err(error) => text(format!("Compaction failed: {error}")),
    }
}

/// The tool groups `/tools` and `/toolsets` know: name and tools.
async fn toolset_list(chat: &Chat) -> Vec<(String, Vec<String>)> {
    let catalog = chat.kernel.tool_registry.security_catalog();
    let mut sets: Vec<(String, Vec<String>)> = vec![(
        "core".into(),
        kernel::tools::CORE_TOOL_NAMES
            .iter()
            .map(|name| name.to_string())
            .collect(),
    )];
    let mut by_action: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (name, security) in &catalog {
        if name.starts_with(kernel::mcp::MCP_TOOL_PREFIX) {
            continue;
        }
        by_action
            .entry(security.action.as_str().to_string())
            .or_default()
            .push(name.clone());
    }
    sets.extend(by_action);
    for server in chat.kernel.mcp().status().await {
        sets.push((format!("mcp:{}", server.name), server.tools));
    }
    for (_, tools) in &mut sets {
        tools.sort();
    }
    sets
}

/// `/toolsets`.
pub async fn toolsets(chat: &mut Chat) -> Outcome {
    let mut shown: Vec<String> = toolset_list(chat)
        .await
        .into_iter()
        .map(|(name, tools)| {
            format!(
                "  {name:<20} {:>3} tool(s)  {}",
                tools.len(),
                truncate(&tools.join(" "), 90)
            )
        })
        .collect();
    shown.push("/tools disable SET or NAME takes them out of what the model is offered; /tools enable brings them back".into());
    lines(shown)
}

/// `/tools [list | disable NAME… | enable NAME…]`. This changes what the
/// model is offered, not what the gate admits.
pub async fn tools(chat: &mut Chat, words: &[&str]) -> Outcome {
    let disabled = chat.session.lock().disabled_tools.clone();
    match words {
        [] | ["list"] => {
            let offered = match chat.kernel.agent_offered_tool_names(chat.thread).await {
                Ok(offered) => offered,
                Err(error) => return text(format!("/tools: {error}")),
            };
            let mut shown = vec![format!("Offered to the model ({}):", offered.len())];
            let mut row = String::from(" ");
            for name in &offered {
                if row.len() + name.len() > 96 {
                    shown.push(std::mem::replace(&mut row, String::from(" ")));
                }
                row.push(' ');
                row.push_str(name);
            }
            if row.len() > 1 {
                shown.push(row);
            }
            if !disabled.is_empty() {
                shown.push(format!(
                    "Disabled here: {}",
                    disabled.iter().cloned().collect::<Vec<_>>().join(" ")
                ));
            }
            shown.push(
                "More tools are found by the model with tool_search; /toolsets lists the groups."
                    .into(),
            );
            lines(shown)
        }
        [action @ ("disable" | "enable"), names @ ..] if !names.is_empty() => {
            let sets = toolset_list(chat).await;
            let known = chat.kernel.tool_registry.security_catalog();
            let mut chosen = Vec::new();
            for name in names {
                if let Some((_, tools)) = sets.iter().find(|(set, _)| set == name) {
                    chosen.extend(tools.iter().cloned());
                } else if known.contains_key(*name) {
                    chosen.push(name.to_string());
                } else {
                    return text(format!(
                        "There is no tool or toolset `{}`; /tools and /toolsets list them.",
                        name.escape_debug()
                    ));
                }
            }
            let disabled = {
                let mut state = chat.session.lock();
                for name in &chosen {
                    if *action == "disable" {
                        state.disabled_tools.insert(name.clone());
                    } else {
                        state.disabled_tools.remove(name);
                    }
                }
                state.disabled_tools.clone()
            };
            match apply_disabled_tools(chat, &disabled).await {
                Ok(offered) => text(format!(
                    "{} {} tool(s); the model is now offered {offered}.",
                    if *action == "disable" {
                        "Disabled"
                    } else {
                        "Enabled"
                    },
                    chosen.len()
                )),
                Err(error) => text(format!("/tools: {error}")),
            }
        }
        _ => text("Use: /tools [list | disable NAME… | enable NAME…]"),
    }
}

/// Offer the conversation's agent every tool it would have but `disabled`.
pub async fn apply_disabled_tools(
    chat: &Chat,
    disabled: &std::collections::BTreeSet<String>,
) -> Result<usize, String> {
    let kernel = &chat.kernel;
    // The full list is what is offered with no limit set.
    kernel
        .set_agent_offered_tools(chat.thread, None)
        .await
        .map_err(|error| error.to_string())?;
    let all = kernel
        .agent_offered_tool_names(chat.thread)
        .await
        .map_err(|error| error.to_string())?;
    if disabled.is_empty() {
        return Ok(all.len());
    }
    let kept: Vec<String> = all
        .into_iter()
        .filter(|name| !disabled.contains(name))
        .collect();
    let count = kept.len();
    kernel
        .set_agent_offered_tools(chat.thread, Some(kept))
        .await
        .map_err(|error| error.to_string())?;
    Ok(count)
}

fn approvals_explained(mode: Approvals) -> &'static str {
    match mode {
        Approvals::Manual => "every tool call that needs an approval is shown to you",
        Approvals::Smart => {
            "a call the kernel can cover with a session rule is approved with that rule; the rest are shown"
        }
        Approvals::Off => {
            "every call a user may approve is approved as it comes; calls that need an administrator are still shown"
        }
    }
}

/// `/approvals [manual|smart|off] [--save]`.
pub fn approvals(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    match words.as_slice() {
        [] => {
            let settings = chat.session.settings();
            let mode = settings.approval_mode();
            let mut shown = vec![format!(
                "Approvals: {} ({}).",
                mode.name(),
                approvals_explained(mode)
            )];
            for rule in &settings.always_allow {
                let what = match rule.kind.as_str() {
                    "exact_arguments" => format!("exactly the call {}", rule.digest),
                    "command_prefix" => format!("{} *", rule.prefix.join(" ")),
                    _ => format!("path {}", rule.prefix.join(" ")),
                };
                shown.push(format!(
                    "  always: {} {what} (in {})",
                    rule.tool, rule.workspace
                ));
            }
            lines(shown)
        }
        [mode] => match Approvals::parse(mode) {
            Some(mode) => {
                chat.session.lock().settings.approvals = mode.name().to_string();
                text(format!(
                    "Approvals: {} ({}).{}",
                    mode.name(),
                    approvals_explained(mode),
                    chat.session.keep(save)
                ))
            }
            None if *mode == "forget" => {
                chat.session.lock().settings.always_allow.clear();
                text(format!(
                    "Forgot the `always` rules.{}",
                    chat.session.keep(save)
                ))
            }
            None => text("Use: /approvals [manual|smart|off|forget|allow …] [--save]"),
        },
        ["allow", rest @ ..] => allow(&chat.session, chat.workspace.as_deref(), rest),
        _ => text("Use: /approvals [manual|smart|off|forget|allow …] [--save]"),
    }
}

/// `/yolo`: approvals off, or back to manual.
pub fn yolo(chat: &mut Chat) -> Outcome {
    let mut state = chat.session.lock();
    let next = if state.settings.approval_mode() == Approvals::Off {
        Approvals::Manual
    } else {
        Approvals::Off
    };
    state.settings.approvals = next.name().to_string();
    text(format!(
        "Approvals: {} ({}).",
        next.name(),
        approvals_explained(next)
    ))
}

/// The answer the settings give a tool approval without asking, if any.
/// The kernel still checks the answer and the call like any other.
/// `workspace` is the chat's: a kept rule applies only in the workspace it
/// was made in.
pub fn auto_answer(
    session: &super::Session,
    workspace: Option<&Path>,
    body: &starlings_sdk::ServerRequestBody,
) -> Option<starlings_sdk::ServerRequestAnswer> {
    use starlings_sdk::{ServerRequestAnswer, ServerRequestBody};
    let ServerRequestBody::ToolApproval {
        tool,
        policy,
        origin,
        session_rule,
        arguments_digest,
        ..
    } = body
    else {
        return None;
    };
    let settings = session.settings();
    // A kept rule, for the person's own calls only (never a sub-agent's).
    if origin.is_none() {
        let here = workspace.map(workspace_key);
        if let Some(answer) = settings.always_allow.iter().find_map(|rule| {
            rule_answer(
                rule,
                here.as_deref(),
                tool,
                arguments_digest,
                session_rule.as_ref(),
            )
        }) {
            return Some(answer);
        }
    }
    match settings.approval_mode() {
        Approvals::Manual => None,
        // The kernel's own offer for this call, as `s` would answer it.
        Approvals::Smart => session_rule
            .as_ref()
            .filter(|_| origin.is_none())
            .map(|offer| ServerRequestAnswer::ApproveSession {
                rule: starlings_tui::chat::suggested_rule(offer),
                approved_by: String::new(),
            }),
        Approvals::Off => (policy == "user").then_some(ServerRequestAnswer::Approve),
    }
}

/// The answer `rule` gives a call of `tool`, or `None` when it does not
/// cover it. An exact rule approves only the same arguments, once each
/// time. A prefix rule (made with a trailing `*`) approves with the kept
/// prefix itself, never the call's broader offer, and only where the kernel
/// offers a rule at all: it offers none for an escalation, another working
/// directory or a background job, so a prefix rule never covers those.
fn rule_answer(
    rule: &super::settings::AlwaysRule,
    workspace: Option<&str>,
    tool: &str,
    digest: &str,
    offer: Option<&starlings_sdk::SessionRuleOffer>,
) -> Option<starlings_sdk::ServerRequestAnswer> {
    use starlings_sdk::{ServerRequestAnswer, SessionRuleRequest};
    if rule.tool != tool || rule.workspace.is_empty() || Some(rule.workspace.as_str()) != workspace
    {
        return None;
    }
    let session = |rule: SessionRuleRequest| ServerRequestAnswer::ApproveSession {
        rule,
        approved_by: String::new(),
    };
    match rule.kind.as_str() {
        "exact_arguments" => (!rule.digest.is_empty() && rule.digest == digest)
            .then_some(ServerRequestAnswer::Approve),
        "command_prefix" => {
            let offer = offer.filter(|offer| offer.kind == "command_prefix")?;
            let words = &rule.prefix;
            (!words.is_empty()
                && words.iter().all(|word| !word.is_empty())
                && offer.suggested.len() >= words.len()
                && offer.suggested[..words.len()] == words[..])
                .then(|| {
                    session(SessionRuleRequest {
                        command_prefix: Some(words.clone()),
                        ..SessionRuleRequest::default()
                    })
                })
        }
        "path_prefix" => {
            let offer = offer.filter(|offer| offer.kind == "path_prefix")?;
            let [kept] = rule.prefix.as_slice() else {
                return None;
            };
            let kept_path = clean_path(kept)?;
            let asked = clean_path(offer.suggested.first()?)?;
            (kept_path.components().next().is_some() && asked.starts_with(&kept_path)).then(|| {
                session(SessionRuleRequest {
                    path_prefix: Some(kept.clone()),
                    ..SessionRuleRequest::default()
                })
            })
        }
        _ => None,
    }
}

/// `path` by its components, without `.`; `None` when it climbs (`..`).
fn clean_path(path: &str) -> Option<PathBuf> {
    use std::path::Component;
    let mut clean = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => return None,
            other => clean.push(other),
        }
    }
    Some(clean)
}

/// How a kept rule names its workspace: the canonical path where there is
/// one.
pub fn workspace_key(workspace: &Path) -> String {
    std::fs::canonicalize(workspace)
        .unwrap_or_else(|_| workspace.to_path_buf())
        .display()
        .to_string()
}

fn keep_rule(session: &super::Session, rule: super::settings::AlwaysRule) -> String {
    {
        let mut state = session.lock();
        if !state.settings.always_allow.contains(&rule) {
            state.settings.always_allow.push(rule);
        }
    }
    format!(
        "Always allowed in this workspace from now on.{} /approvals lists the rules; /approvals forget drops them.",
        session.keep(true)
    )
}

/// Keep the call of `tool` whose arguments have `digest` as an exact
/// `always` rule for `workspace` (the `a` key).
pub fn remember_always(
    session: &super::Session,
    workspace: Option<&Path>,
    tool: &str,
    digest: &str,
) -> String {
    let Some(workspace) = workspace else {
        return "Not kept: this chat has no workspace to keep the rule for.".into();
    };
    if tool.is_empty() || digest.is_empty() {
        return "Not kept: the request names no exact call.".into();
    }
    keep_rule(
        session,
        super::settings::AlwaysRule {
            tool: tool.to_string(),
            kind: "exact_arguments".into(),
            prefix: Vec::new(),
            digest: digest.to_string(),
            workspace: workspace_key(workspace),
        },
    )
}

/// `/approvals allow TOOL WORD… *` (a command prefix) or `/approvals allow
/// TOOL path PATH` (a workspace path and what is under it).
fn allow(session: &super::Session, workspace: Option<&Path>, words: &[&str]) -> Outcome {
    const USE: &str = "Use: /approvals allow TOOL WORD… * (commands starting with those words) or /approvals allow TOOL path PATH";
    let Some(workspace) = workspace else {
        return text("Not kept: this chat has no workspace to keep the rule for.");
    };
    let (kind, prefix) = match words {
        [_, "path", path] => match clean_path(path) {
            Some(clean) if clean.components().next().is_some() => {
                ("path_prefix", vec![(*path).to_string()])
            }
            _ => return text("The path must name something and not climb out with `..`."),
        },
        [_, argv @ .., "*"] if !argv.is_empty() && !argv.contains(&"*") => (
            "command_prefix",
            argv.iter().map(|word| (*word).to_string()).collect(),
        ),
        _ => return text(USE),
    };
    text(keep_rule(
        session,
        super::settings::AlwaysRule {
            tool: words[0].to_string(),
            kind: kind.into(),
            prefix,
            digest: String::new(),
            workspace: workspace_key(workspace),
        },
    ))
}

/// `/reasoning [low|medium|high|default | show|hide|full] [--save]`.
pub async fn reasoning(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    match words.as_slice() {
        [] => text(format!(
            "Reasoning effort: {}; display: {}.",
            chat.kernel
                .agent_reasoning_effort(chat.thread)
                .map_or("the provider's default", |effort| effort.as_str()),
            chat.session.settings().reasoning
        )),
        [word] => {
            let view = match *word {
                "show" | "on" => Some(ReasoningView::Summary),
                "hide" | "off" => Some(ReasoningView::Hide),
                "full" => Some(ReasoningView::Full),
                _ => None,
            };
            if let Some(view) = view {
                chat.session.lock().settings.reasoning = view.name().to_string();
                return text(format!(
                    "Reasoning display: {}.{}",
                    view.name(),
                    chat.session.keep(save)
                ));
            }
            let effort =
                match *word {
                    "default" | "none" | "auto" => None,
                    level => match level.parse::<kernel::connector::ReasoningEffort>() {
                        Ok(effort) => Some(effort),
                        Err(_) => return text(
                            "Use: /reasoning [low|medium|high|default | show|hide|full] [--save]",
                        ),
                    },
                };
            if let Err(error) = chat
                .kernel
                .set_agent_reasoning_effort(chat.thread, effort)
                .await
            {
                return text(format!("/reasoning: {error}"));
            }
            chat.config.provider.reasoning_effort = effort;
            let kept = if save {
                let path = chat.session.lock().config_path.clone();
                match path {
                    Some(path) => match write_provider_key(
                        &path,
                        "reasoning_effort",
                        effort.map(|effort| effort.as_str()),
                    ) {
                        Ok(()) => format!(" Saved to {}.", path.display()),
                        Err(error) => format!(" Not saved: {error}"),
                    },
                    None => " Not saved: this session has no configuration file.".to_string(),
                }
            } else {
                String::new()
            };
            text(format!(
                "Reasoning effort: {}.{kept}",
                effort.map_or("the provider's default", |effort| effort.as_str())
            ))
        }
        _ => text("Use: /reasoning [low|medium|high|default | show|hide|full] [--save]"),
    }
}

/// Write `[provider] key` (or remove it) in the configuration at `path`,
/// keeping every other line.
fn write_provider_key(
    path: &std::path::Path,
    key: &str,
    value: Option<&str>,
) -> Result<(), String> {
    let existing = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut document: toml_edit::DocumentMut = existing
        .parse()
        .map_err(|error| format!("the configuration is not valid TOML: {error}"))?;
    match value {
        Some(value) => {
            if !document.contains_key("provider") {
                document["provider"] = toml_edit::table();
            }
            document["provider"][key] = toml_edit::value(value);
        }
        None => {
            if let Some(table) = document
                .get_mut("provider")
                .and_then(|item| item.as_table_like_mut())
            {
                table.remove(key);
            }
        }
    }
    let text = document.to_string();
    kernel::config::Config::from_toml(&text)
        .map_err(|error| format!("the new configuration does not load: {error}"))?;
    kernel::config::write_owner_only_atomic(path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// `/fast [on|off]`: the provider's faster service tier, where the build
/// has it.
pub async fn fast(chat: &mut Chat, name: &str, argument: &str) -> Outcome {
    super::fronts::extension(
        chat,
        super::ext::Feature::ServiceTier,
        name,
        argument,
        "The provider adapters of this build send no service tier; requests run at the provider's standard one.",
    )
    .await
}

fn personality_text(chat: &Chat, name: &str) -> Option<String> {
    chat.session
        .settings()
        .personalities
        .get(name)
        .cloned()
        .or_else(|| {
            PERSONALITIES
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, text)| text.to_string())
        })
}

/// Give the conversation's agent the personality `name` (`None` takes it
/// away): its instructions follow the system prompt.
pub async fn apply_personality(chat: &Chat, name: Option<&str>) -> Result<(), String> {
    let base = {
        let mut state = chat.session.lock();
        state
            .base_prompt
            .get_or_insert_with(|| chat.kernel.default_system_prompt())
            .clone()
    };
    let prompt = match name {
        Some(name) => {
            let instructions = personality_text(chat, name)
                .ok_or_else(|| format!("there is no personality `{}`", name.escape_debug()))?;
            format!("{base}\n\nHow to speak: {instructions}")
        }
        None => base,
    };
    chat.kernel
        .set_agent_system_prompt(chat.thread, &prompt)
        .await
        .map_err(|error| error.to_string())?;
    chat.session.lock().personality = name.map(str::to_string);
    Ok(())
}

/// `/personality [NAME|none] [--save]`.
pub async fn personality(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    match words.as_slice() {
        [] => {
            let current = chat.session.lock().personality.clone();
            let settings = chat.session.settings();
            let mut shown: Vec<String> = settings
                .personalities
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str()))
                .chain(
                    PERSONALITIES
                        .iter()
                        .filter(|(name, _)| !settings.personalities.contains_key(*name))
                        .copied(),
                )
                .map(|(name, text)| {
                    format!(
                        "  {name:<10} {}{}",
                        truncate(text, 80),
                        if current.as_deref() == Some(name) {
                            "  (in use)"
                        } else {
                            ""
                        }
                    )
                })
                .collect();
            shown.push(
                "Use: /personality NAME|none [--save]; [chat.personalities] adds your own".into(),
            );
            lines(shown)
        }
        [name] => {
            let chosen = (!matches!(*name, "none" | "off" | "default")).then_some(*name);
            match apply_personality(chat, chosen).await {
                Ok(()) => {
                    if save {
                        chat.session.lock().settings.personality =
                            chosen.unwrap_or_default().to_string();
                    }
                    text(format!(
                        "Personality: {}.{}",
                        chosen.unwrap_or("none"),
                        chat.session.keep(save)
                    ))
                }
                Err(error) => text(format!("/personality: {error}; /personality lists them")),
            }
        }
        _ => text("Use: /personality [NAME|none] [--save]"),
    }
}

/// `/reload [mcp|skills|config]`: with no word, all three.
pub async fn reload(chat: &mut Chat, words: &[&str]) -> Outcome {
    let what = match words {
        [] => ["config", "mcp", "skills"].to_vec(),
        [one @ ("config" | "mcp" | "skills")] => vec![*one],
        _ => return text("Use: /reload [mcp|skills|config]"),
    };
    let mut shown = Vec::new();
    for part in what {
        match part {
            "config" => {
                let path = chat.session.lock().config_path.clone();
                let Some(path) = path else {
                    shown.push("config: this session has no configuration file".into());
                    continue;
                };
                match kernel::config::Config::try_load_from(&path) {
                    Ok(mut config) => {
                        crate::credentials::hydrate(&mut config);
                        let (settings, warning) =
                            super::settings::ChatSettings::from_config(&config);
                        // The model and provider of this conversation stay
                        // as /model left them.
                        config.llm_provider = chat.config.llm_provider.clone();
                        config.default_model = chat.config.default_model.clone();
                        chat.config = config;
                        chat.session.lock().settings = settings;
                        shown.push(format!("config: read {} again", path.display()));
                        shown.extend(warning);
                        shown.extend(
                            crate::session::load_project_instructions(
                                &chat.kernel,
                                chat.config.project_instructions.enabled,
                                chat.workspace.as_deref(),
                                chat.config.project_instructions.max_bytes,
                            )
                            .await,
                        );
                    }
                    Err(error) => shown.push(format!("config: not reloaded: {error}")),
                }
            }
            "mcp" => {
                if let Err(error) = chat.kernel.configure_mcp(chat.config.mcp.clone()) {
                    shown.push(format!("mcp: {error}"));
                    continue;
                }
                let servers = chat.kernel.connect_mcp_servers().await;
                shown.push(format!(
                    "mcp: {} server(s), {} tool(s)",
                    servers.len(),
                    servers
                        .iter()
                        .map(|server| server.tools.len())
                        .sum::<usize>()
                ));
            }
            _ => {
                chat.kernel
                    .context_manager
                    .set_skill_config(chat.config.skills);
                match chat.kernel.maintain_skills() {
                    Ok((installed, (stale, archived, reactivated))) => shown.push(format!(
                        "skills: {installed} starter skill(s) written, {stale} now stale, {archived} archived, {reactivated} active again"
                    )),
                    Err(error) => shown.push(format!("skills: {error}")),
                }
            }
        }
    }
    lines(shown)
}

/// Delete the conversations untouched for `days` days, but not this one.
pub async fn prune(chat: &Chat, days: u32) -> usize {
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(i64::from(days))).to_rfc3339();
    let current = chat.thread.to_string();
    let mut pruned = 0;
    for (conversation, agent, updated) in chat.kernel.context_manager.list_conversations() {
        if agent != current
            && updated.as_str() < cutoff.as_str()
            && chat
                .kernel
                .context_manager
                .delete_conversation(&conversation)
                .is_ok()
        {
            pruned += 1;
        }
    }
    pruned
}

/// `/autoprune [DAYS|off|status|now] [--save]`.
pub fn autoprune(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    let current = chat.session.lock().settings.autoprune_days;
    let days = match words.as_slice() {
        [] | ["status"] => {
            return text(match current {
                0 => "Autoprune is off: conversations are kept. /autoprune DAYS turns it on.".to_string(),
                days => format!("Autoprune: conversations untouched for {days} day(s) are deleted when a session starts."),
            })
        }
        ["off" | "later"] => 0,
        ["on"] => 30,
        [days] => match days.parse::<u32>() {
            Ok(days) if days > 0 => days,
            _ => return text("Use: /autoprune [DAYS|off|status] [--save]"),
        },
        _ => return text("Use: /autoprune [DAYS|off|status] [--save]"),
    };
    chat.session.lock().settings.autoprune_days = days;
    text(format!(
        "{}{}",
        match days {
            0 => "Autoprune off.".to_string(),
            days => format!("Autoprune: {days} day(s), from the next session start."),
        },
        chat.session.keep(save)
    ))
}

fn attach(chat: &Chat, name: String, bytes: Vec<u8>) -> Outcome {
    let Some(media_type) = host::image_type(&bytes) else {
        return text(format!(
            "{name} is not an image a model takes ({}).",
            kernel::vision::IMAGE_MEDIA_TYPES.join(", ")
        ));
    };
    if bytes.len() > kernel::vision::MAX_IMAGE_BYTES {
        return text(format!(
            "{name} is larger than {} MiB.",
            kernel::vision::MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let mut state = chat.session.lock();
    if state.attachments.len() >= kernel::vision::MAX_IMAGES_PER_REQUEST {
        return text(format!(
            "A message takes at most {} images.",
            kernel::vision::MAX_IMAGES_PER_REQUEST
        ));
    }
    let size = bytes.len();
    state.attachments.push(Attachment {
        name: name.clone(),
        media_type: media_type.to_string(),
        bytes: std::sync::Arc::new(bytes),
    });
    client(
        vec![format!(
            "Attached {name} ({media_type}, {} KB). It goes with your next message.",
            size.div_ceil(1024)
        )],
        ClientEffect::Attached { name },
    )
}

/// `/image PATH`.
pub fn image(chat: &mut Chat, argument: &str) -> Outcome {
    if argument.is_empty() {
        return text("Use: /image PATH");
    }
    if argument == "clear" {
        chat.session.lock().attachments.clear();
        return text("Attachments cleared.");
    }
    let path = super::refs::resolve(
        argument.trim_matches(['"', '\'']),
        chat.workspace.as_deref(),
    );
    match std::fs::read(&path) {
        Ok(bytes) => attach(
            chat,
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image".into()),
            bytes,
        ),
        Err(error) => text(format!("/image: cannot read {}: {error}", path.display())),
    }
}

/// `/paste`: the image on the clipboard.
pub fn paste(chat: &mut Chat) -> Outcome {
    let program = chat.session.lock().image_program.clone();
    match host::clipboard_image(program.as_deref()) {
        Ok(bytes) => attach(chat, "clipboard image".into(), bytes),
        Err(error) => text(format!(
            "/paste: {error}. Text is pasted with your terminal's paste key."
        )),
    }
}

/// `/init [NOTES]`: the agent writes AGENTS.md.
pub fn init(chat: &mut Chat, notes: &str) -> Outcome {
    let existing = chat
        .workspace
        .as_ref()
        .is_some_and(|workspace| workspace.join("AGENTS.md").is_file());
    let mut prompt = format!(
        "{} AGENTS.md at the root of this workspace: the instructions an AI coding agent needs to work here. \
         Look at the repository first (the layout, the build files, the README, the tests and CI). \
         Write: a one-paragraph overview; the commands to build, test, lint and run, exactly as they are run here; \
         how the code is organised; the conventions the code follows; and what must not be done. \
         Only state what you found in the repository; keep it under 150 lines.",
        if existing { "Update" } else { "Write" }
    );
    if !notes.is_empty() {
        prompt.push_str(&format!("\n\nNotes from the user: {notes}"));
    }
    turn(
        vec![format!(
            "{} AGENTS.md from a look at the repository.",
            if existing { "Updating" } else { "Writing" }
        )],
        prompt,
    )
}

/// `/learn WHAT`: the agent writes a skill.
pub fn learn(what: &str) -> Outcome {
    if what.is_empty() {
        return text("Use: /learn WHAT (a directory, a URL, notes, or `this conversation`)");
    }
    turn(
        vec!["Learning a skill from it.".into()],
        format!(
            "Make a reusable skill from the following: {what}\n\n\
             If it names directories, files or URLs, read them first; if it refers to this conversation, use what was done here. \
             Work out the procedure someone would repeat: when it applies, the steps in order, the commands, and what can go wrong. \
             Then save it as a skill with the skill_propose tool (a short lowercase name, a one-line description of when to use it, \
             the tools it needs, and the steps as the body). Say the skill's name when it is saved, or why it could not be saved."
        ),
    )
}

/// `/refine [FOCUS]`: the memory and skill review, now.
pub async fn refine(chat: &mut Chat, focus: &str) -> Outcome {
    let conversation = match chat.kernel.agent_conversation_id(chat.thread).await {
        Ok(conversation) => conversation,
        Err(error) => return text(format!("/refine: {error}")),
    };
    let mut messages = chat
        .kernel
        .context_manager
        .load_conversation(&conversation)
        .unwrap_or_default();
    if !messages.iter().any(|message| message.role == "assistant") {
        return text("Nothing to learn from yet.");
    }
    if !focus.is_empty() {
        messages.push(kernel::connector::StandardMessage {
            role: "user".into(),
            content: format!(
                "When reviewing this conversation, pay particular attention to: {focus}"
            ),
            tool_call_id: None,
            tool_calls: None,
            provider_metadata: None,
            attachments: Vec::new(),
        });
    }
    let request = kernel::context::review::ReviewRequest {
        agent: chat.thread,
        conversation,
        messages,
        memory: true,
        skill: true,
    };
    match chat.kernel.run_review(&request).await {
        Ok(report) => {
            let mut shown = vec![format!(
                "Review done ({} tokens): {} memory entr{} written{}.",
                report.tokens,
                report.memories.len(),
                if report.memories.len() == 1 {
                    "y"
                } else {
                    "ies"
                },
                match &report.skill {
                    Some((name, version)) => format!(", skill {name} {version} written"),
                    None => ", no skill".to_string(),
                }
            )];
            shown.extend(
                report
                    .refused
                    .iter()
                    .map(|refused| format!("  not kept: {refused}")),
            );
            shown.push("/memory lists what is remembered; /skills lists the skills.".into());
            lines(shown)
        }
        Err(error) => text(format!("/refine: {error}")),
    }
}

/// `/review [INSTRUCTIONS]`: an independent agent, in a conversation of its
/// own, checks the work this one did.
pub async fn review(chat: &mut Chat, instructions: &str) -> Outcome {
    let history = crate::commands::recent_history(&chat.kernel, chat.thread, 30).await;
    if history.is_empty() {
        return text("There is no work to review yet.");
    }
    let mut prompt = String::from(
        "You are an independent reviewer. Another agent did the work described in the conversation below, \
         in this same workspace. Check it yourself: read the files it changed, compare them with what was \
         asked, and run read-only checks where they help. Do not change anything. Report what is wrong or \
         missing, most serious first, each with the file and line and why it matters; then what you checked \
         and found correct. If you found no problem, say so plainly.\n\n<conversation>\n",
    );
    for (role, content) in &history {
        let content: String = content.chars().take(6_000).collect();
        prompt.push_str(&format!("{role}: {content}\n\n"));
    }
    prompt.push_str("</conversation>");
    if !instructions.is_empty() {
        prompt.push_str(&format!(
            "\n\nThe user asks the review to cover: {instructions}"
        ));
    }
    let shown = format!(
        "review{}",
        if instructions.is_empty() {
            String::new()
        } else {
            format!(": {instructions}")
        }
    );
    match super::work::start_background(chat, prompt, shown, false).await {
        Ok(id) => text(format!(
            "An independent reviewer started as bg {id}; its report is shown here when it ends."
        )),
        Err(error) => text(format!("/review: {error}")),
    }
}

/// `/curator [status|run]`.
pub fn curator(chat: &mut Chat, words: &[&str]) -> Outcome {
    let config = chat.kernel.context_manager.skill_config();
    match words {
        [] | ["status"] => text(format!(
            "Skills the agent wrote go stale after {} day(s) without use and are archived after {}; using one makes it active again. Skills you installed or trusted are never touched. /curator run does the upkeep now.",
            config.stale_after_days, config.archive_after_days
        )),
        ["run"] => match chat.kernel.maintain_skills() {
            Ok((_, (stale, archived, reactivated))) => text(format!(
                "Upkeep done: {stale} skill(s) now stale, {archived} archived, {reactivated} active again."
            )),
            Err(error) => text(format!("/curator: {error}")),
        },
        _ => text("Use: /curator [status|run]"),
    }
}

/// `/bundles`.
pub fn bundles(chat: &mut Chat) -> Outcome {
    let settings = chat.session.settings();
    if settings.bundles.is_empty() {
        return text("No skill bundles. [chat.bundles] NAME = [\"skill-a\", \"skill-b\"] makes /NAME turn those skills on together.");
    }
    lines(
        settings
            .bundles
            .iter()
            .map(|(name, skills)| format!("  /{name:<16} {}", skills.join(", ")))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use starlings_sdk::{
        ApprovalOrigin, ServerRequestAnswer, ServerRequestBody, SessionRuleOffer,
        SessionRuleRequest,
    };

    fn call(policy: &str, digest: &str, offer: Option<SessionRuleOffer>) -> ServerRequestBody {
        ServerRequestBody::ToolApproval {
            call_id: "c".into(),
            tool: "run_command".into(),
            arguments_summary: String::new(),
            arguments_digest: digest.into(),
            action: None,
            policy: policy.into(),
            origin: None,
            session_rule: offer,
        }
    }

    fn approval(policy: &str, offer: Option<SessionRuleOffer>) -> ServerRequestBody {
        call(policy, "", offer)
    }

    fn offer(kind: &str, suggested: &[&str]) -> SessionRuleOffer {
        SessionRuleOffer {
            kind: kind.into(),
            suggested: suggested.iter().map(|word| word.to_string()).collect(),
        }
    }

    fn rule(kind: &str, prefix: &[&str], digest: &str, workspace: &str) -> AlwaysRule {
        AlwaysRule {
            tool: "run_command".into(),
            kind: kind.into(),
            prefix: prefix.iter().map(|word| word.to_string()).collect(),
            digest: digest.into(),
            workspace: workspace.into(),
        }
    }

    use super::super::settings::AlwaysRule;

    #[test]
    fn approvals_are_answered_by_mode() {
        let session = super::super::Session::default();
        let cargo = offer("command_prefix", &["cargo", "test"]);
        // Manual: everything is shown.
        assert_eq!(
            auto_answer(&session, None, &approval("user", Some(cargo.clone()))),
            None
        );
        // Smart: the kernel's offer for the call, as `s` answers it.
        session.lock().settings.approvals = "smart".into();
        assert!(matches!(
            auto_answer(&session, None, &approval("user", Some(cargo))),
            Some(ServerRequestAnswer::ApproveSession { .. })
        ));
        assert_eq!(auto_answer(&session, None, &approval("user", None)), None);
        // Off: what a user may approve; never what needs an administrator.
        session.lock().settings.approvals = "off".into();
        assert_eq!(
            auto_answer(&session, None, &approval("user", None)),
            Some(ServerRequestAnswer::Approve)
        );
        assert_eq!(
            auto_answer(&session, None, &approval("administrator", None)),
            None
        );
    }

    #[test]
    fn the_a_key_keeps_the_exact_call_for_its_workspace_only() {
        let directory = tempfile::tempdir().unwrap();
        let (here, there) = (directory.path().join("a"), directory.path().join("b"));
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(&there).unwrap();
        let session = super::super::Session::default();
        // Nothing to keep without a digest or a workspace.
        assert!(remember_always(&session, Some(&here), "run_command", "").starts_with("Not kept"));
        assert!(remember_always(&session, None, "run_command", "sha256:1").starts_with("Not kept"));
        assert!(session.settings().always_allow.is_empty());
        remember_always(&session, Some(&here), "run_command", "sha256:1");
        let any = Some(offer("command_prefix", &["git"]));
        // The same call, here: approved once, as itself (not a session rule).
        assert_eq!(
            auto_answer(
                &session,
                Some(&here),
                &call("user", "sha256:1", any.clone())
            ),
            Some(ServerRequestAnswer::Approve)
        );
        // Other arguments, another workspace, another tool: asked.
        assert_eq!(
            auto_answer(
                &session,
                Some(&here),
                &call("user", "sha256:2", any.clone())
            ),
            None
        );
        assert_eq!(
            auto_answer(
                &session,
                Some(&there),
                &call("user", "sha256:1", any.clone())
            ),
            None
        );
        assert_eq!(
            auto_answer(&session, None, &call("user", "sha256:1", any.clone())),
            None
        );
        let mut other_tool = call("user", "sha256:1", any.clone());
        if let ServerRequestBody::ToolApproval { tool, .. } = &mut other_tool {
            *tool = "write_file".into();
        }
        assert_eq!(auto_answer(&session, Some(&here), &other_tool), None);
        // A sub-agent's call is never answered by a kept rule.
        let mut delegated = call("user", "sha256:1", any);
        if let ServerRequestBody::ToolApproval { origin, .. } = &mut delegated {
            *origin = Some(ApprovalOrigin {
                agent_id: "a".into(),
                step_id: "s".into(),
                role: "implementer".into(),
            });
        }
        assert_eq!(auto_answer(&session, Some(&here), &delegated), None);
    }

    #[test]
    fn prefix_rules_match_whole_words_or_path_components_and_answer_with_the_kept_prefix() {
        let ws = "/work";
        let git = rule("command_prefix", &["git", "status"], "", ws);
        let answer = |rule: &AlwaysRule, offer: Option<SessionRuleOffer>| {
            rule_answer(rule, Some(ws), "run_command", "sha256:9", offer.as_ref())
        };
        // Approved with the kept prefix, not the call's broader offer.
        assert_eq!(
            answer(
                &git,
                Some(offer("command_prefix", &["git", "status", "--short"]))
            ),
            Some(ServerRequestAnswer::ApproveSession {
                rule: SessionRuleRequest {
                    command_prefix: Some(vec!["git".into(), "status".into()]),
                    ..SessionRuleRequest::default()
                },
                approved_by: String::new(),
            })
        );
        // Words, not characters; no offer (an escalation, cwd or
        // background call) or another kind: asked.
        assert_eq!(
            answer(&git, Some(offer("command_prefix", &["git", "statusx"]))),
            None
        );
        assert_eq!(answer(&git, Some(offer("command_prefix", &["git"]))), None);
        assert_eq!(answer(&git, None), None);
        assert_eq!(answer(&git, Some(offer("path_prefix", &["git"]))), None);
        // An empty prefix, an empty word or an exact rule without a digest
        // covers nothing.
        for broken in [
            rule("command_prefix", &[], "", ws),
            rule("command_prefix", &[""], "", ws),
            rule("exact_arguments", &[], "", ws),
            rule("path_prefix", &[], "", ws),
            rule("path_prefix", &[""], "", ws),
            rule("unknown", &["git"], "", ws),
        ] {
            assert_eq!(
                answer(&broken, Some(offer("command_prefix", &["git"]))),
                None
            );
            assert_eq!(answer(&broken, Some(offer("path_prefix", &["src"]))), None);
        }
        assert_eq!(
            rule_answer(
                &rule("exact_arguments", &[], "", ws),
                Some(ws),
                "run_command",
                "",
                None
            ),
            None
        );
        // Paths by component: proj covers proj/a, not project-secrets, and
        // nothing that climbs out.
        let proj = rule("path_prefix", &["home/u/proj"], "", ws);
        assert!(answer(&proj, Some(offer("path_prefix", &["home/u/proj/a.rs"]))).is_some());
        assert!(answer(&proj, Some(offer("path_prefix", &["./home/u/proj"]))).is_some());
        assert_eq!(
            answer(
                &proj,
                Some(offer("path_prefix", &["home/u/project-secrets"]))
            ),
            None
        );
        assert_eq!(
            answer(
                &proj,
                Some(offer("path_prefix", &["home/u/proj/../secrets"]))
            ),
            None
        );
        // A rule without a workspace applies nowhere.
        let nowhere = rule("command_prefix", &["git"], "", "");
        assert_eq!(
            rule_answer(
                &nowhere,
                Some(""),
                "run_command",
                "",
                Some(&offer("command_prefix", &["git"]))
            ),
            None
        );
    }

    #[test]
    fn a_prefix_rule_needs_an_explicit_wildcard() {
        let directory = tempfile::tempdir().unwrap();
        let session = super::super::Session::default();
        let here = Some(directory.path());
        for refused in [
            &["run_command", "git", "status"][..],
            &["run_command", "*"],
            &["run_command", "git", "*", "x", "*"],
            &["write_file", "path", ".."],
            &["write_file", "path", "."],
        ] {
            allow(&session, here, refused);
        }
        assert!(session.settings().always_allow.is_empty());
        allow(&session, None, &["run_command", "git", "*"]);
        assert!(session.settings().always_allow.is_empty());
        allow(&session, here, &["run_command", "git", "status", "*"]);
        allow(&session, here, &["write_file", "path", "src"]);
        let kept = session.settings().always_allow;
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].kind, "command_prefix");
        assert_eq!(kept[0].prefix, ["git", "status"]);
        assert_eq!(kept[0].workspace, workspace_key(directory.path()));
        assert_eq!(kept[1].kind, "path_prefix");
    }
}
