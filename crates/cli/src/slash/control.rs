//! Commands that change what the agent does or is offered: `!command`,
//! branching and going back, compaction, tools, approvals, reasoning,
//! personalities, attachments and on-demand reviews.

use std::path::Path;
use std::time::Duration;

use starlings_tui::chat::{truncate, Choice, ChoiceRun, ReasoningView};

use super::{client, host, lines, save_flag, short, text, turn, Attachment, ClientEffect};
use crate::commands::{Chat, Effect, Outcome};
use kernel::approvals::{AllowRule, ApprovalMode, ApprovalSettings};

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

/// The tool groups `/tools` and `/toolsets` know: the kernel's named
/// toolsets ([`kernel::toolsets`]) and one per MCP server.
async fn toolset_list(chat: &Chat) -> Vec<(String, Vec<String>)> {
    let mut sets: Vec<(String, Vec<String>)> =
        kernel::toolsets::list(&chat.config.toolsets, &chat.kernel.tool_registry)
            .into_iter()
            .map(|set| (set.name, set.tools))
            .collect();
    for server in chat.kernel.mcp().status().await {
        let mut tools = server.tools;
        tools.sort();
        sets.push((format!("mcp:{}", server.name), tools));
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

fn approvals_explained(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Manual => "every tool call that needs an approval is shown to you",
        ApprovalMode::Smart => {
            "a second model screens each call: clear ones are approved or denied, the rest are shown"
        }
        ApprovalMode::Off => {
            "every call a user may approve is approved as it comes; calls that need an administrator are still shown"
        }
    }
}

/// Write the hub's `[approvals]` settings to the session's configuration
/// file when `save` is set.
fn keep_approvals(
    chat_session: &super::Session,
    settings: &ApprovalSettings,
    save: bool,
) -> String {
    if !save {
        return String::new();
    }
    match chat_session.lock().config_path.clone() {
        None => " Not saved: this session has no configuration file.".into(),
        Some(path) => match super::settings::save_approvals(&path, settings) {
            Ok(()) => format!(" Saved to {}.", path.display()),
            Err(error) => format!(" Not saved: {error}"),
        },
    }
}

/// `/approvals [manual|smart|off|forget|allow …] [--save]`: the hub's
/// `[approvals]` settings, the one place approvals are decided.
pub fn approvals(chat: &mut Chat, words: &[&str]) -> Outcome {
    const USE: &str = "Use: /approvals [manual|smart|off|forget|allow …] [--save]";
    let (words, save) = save_flag(words);
    match words.as_slice() {
        [] => {
            let settings = chat.hub.approvals();
            let mut shown = vec![format!(
                "Approvals: {} ({}).",
                settings.mode(),
                approvals_explained(settings.mode())
            )];
            for rule in &settings.always_allow {
                shown.push(format!("  always: {}", rule.describe()));
            }
            lines(shown)
        }
        ["forget"] => {
            chat.hub
                .update_approvals(|settings| settings.always_allow.clear());
            text(format!(
                "Forgot the `always` rules.{}",
                keep_approvals(&chat.session, &chat.hub.approvals(), save)
            ))
        }
        ["allow", rest @ ..] => text(match allow_rule(chat.workspace.as_deref(), rest) {
            Ok(rule) => keep_rule(&chat.hub, &chat.session, rule),
            Err(refused) => refused.to_string(),
        }),
        [mode] => match mode.parse::<ApprovalMode>() {
            Ok(mode) => {
                chat.hub.set_approval_mode(mode);
                text(format!(
                    "Approvals: {mode} ({}).{}",
                    approvals_explained(mode),
                    keep_approvals(&chat.session, &chat.hub.approvals(), save)
                ))
            }
            Err(_) => text(USE),
        },
        _ => text(USE),
    }
}

/// `/emergency [stop [REASON]|resume]`: the installation's emergency stop
/// (`starlings pause`), from the chat, the TUI, the desktop or the dashboard.
pub fn emergency(chat: &mut Chat, words: &[&str]) -> Outcome {
    let data_dir = chat.config.data_dir.clone();
    text(match words {
        [] => crate::estop_cmd::describe(kernel::estop::status_at(&data_dir).as_ref()),
        ["stop", reason @ ..] => {
            crate::estop_cmd::switch(&data_dir, Some(&reason.join(" ")), "chat")
        }
        ["resume"] => crate::estop_cmd::switch(&data_dir, None, "chat"),
        _ => "Use: /emergency [stop [REASON]|resume]".into(),
    })
}

/// `/vault [status|unlock|lock]`: the encrypted vault for this session's
/// kernel. Unlocking takes the passphrase from the environment
/// (`[vault] passphrase_env` or `STARLINGS_VAULT_PASSPHRASE`), never from
/// the chat, where it would be shown and kept.
pub fn vault(chat: &mut Chat, words: &[&str]) -> Outcome {
    let data_dir = chat.config.data_dir.clone();
    text(match words {
        [] | ["status"] => match (
            kernel::vault::Vault::exists(&data_dir),
            chat.kernel.vault_store().is_some(),
        ) {
            (false, _) => "No vault yet: `starlings vault init` makes one.".into(),
            (true, true) => "The vault is unlocked for this session.".into(),
            (true, false) => "The vault is locked. /vault unlock opens it.".into(),
        },
        ["unlock"] => match crate::vault_cmd::passphrase_from_env(&chat.config) {
            None => "Set the passphrase in the environment ([vault] passphrase_env or STARLINGS_VAULT_PASSPHRASE) before starting; it is never typed into the chat.".into(),
            Some(passphrase) => match chat.kernel.unlock_vault(&data_dir, &passphrase) {
                Ok(()) => "The vault is unlocked for this session.".into(),
                Err(error) => format!("The vault stays locked: {error}"),
            },
        },
        ["lock"] => {
            if chat.kernel.lock_vault() {
                "The vault is locked; its key is gone from memory.".into()
            } else {
                "The vault was not unlocked.".into()
            }
        }
        _ => "Use: /vault [status|unlock|lock]".into(),
    })
}

/// `/yolo`: approvals off, or back to manual.
pub fn yolo(chat: &mut Chat) -> Outcome {
    let next = if chat.hub.approvals().mode() == ApprovalMode::Off {
        ApprovalMode::Manual
    } else {
        ApprovalMode::Off
    };
    chat.hub.set_approval_mode(next);
    text(format!(
        "Approvals: {next} ({}).",
        approvals_explained(next)
    ))
}

/// How a kept rule names its workspace: the canonical path where there is
/// one.
pub fn workspace_key(workspace: &Path) -> String {
    harness_server::approval_workspace_key(workspace)
}

/// Add `rule` to the hub's allow rules and save them.
fn keep_rule(
    hub: &harness_server::ConversationHub,
    session: &super::Session,
    rule: AllowRule,
) -> String {
    hub.update_approvals(|settings| {
        if !settings.always_allow.contains(&rule) {
            settings.always_allow.push(rule);
        }
    });
    format!(
        "Always allowed in this workspace from now on.{} /approvals lists the rules; /approvals forget drops them.",
        keep_approvals(session, &hub.approvals(), true)
    )
}

/// The exact rule the `a` key keeps: the call of `tool` whose arguments
/// have `digest`, in `workspace` only.
pub fn exact_rule(
    workspace: Option<&Path>,
    tool: &str,
    digest: &str,
) -> Result<AllowRule, &'static str> {
    let workspace =
        workspace.ok_or("Not kept: this chat has no workspace to keep the rule for.")?;
    if tool.is_empty() || digest.is_empty() {
        return Err("Not kept: the request names no exact call.");
    }
    Ok(AllowRule {
        tool: tool.to_string(),
        digest: Some(digest.to_string()),
        workspace: Some(workspace_key(workspace)),
        ..AllowRule::default()
    })
}

/// Keep the exact call as an `always` rule (the `a` key).
pub fn remember_always(
    hub: &harness_server::ConversationHub,
    session: &super::Session,
    workspace: Option<&Path>,
    tool: &str,
    digest: &str,
) -> String {
    match exact_rule(workspace, tool, digest) {
        Ok(rule) => keep_rule(hub, session, rule),
        Err(refused) => refused.to_string(),
    }
}

/// `/approvals allow TOOL WORD… *` (commands starting with those words) or
/// `/approvals allow TOOL path PATH` (a workspace path and what is under
/// it), for this workspace. A prefix needs the explicit `*`.
fn allow_rule(workspace: Option<&Path>, words: &[&str]) -> Result<AllowRule, &'static str> {
    const USE: &str = "Use: /approvals allow TOOL WORD… * (commands starting with those words) or /approvals allow TOOL path PATH";
    let workspace =
        workspace.ok_or("Not kept: this chat has no workspace to keep the rule for.")?;
    let mut rule = AllowRule {
        tool: words.first().ok_or(USE)?.to_string(),
        workspace: Some(workspace_key(workspace)),
        ..AllowRule::default()
    };
    match words {
        [_, "path", path] => {
            let climbs = path.starts_with(['/', '\\'])
                || path.as_bytes().get(1) == Some(&b':')
                || Path::new(path).components().any(|part| {
                    matches!(
                        part,
                        std::path::Component::ParentDir
                            | std::path::Component::RootDir
                            | std::path::Component::Prefix(_)
                    )
                });
            let names = Path::new(path)
                .components()
                .any(|part| matches!(part, std::path::Component::Normal(_)));
            if climbs || !names {
                return Err("The path must be inside the workspace: relative, naming something, without `..`.");
            }
            rule.path = Some(format!("{}/*", path.trim_end_matches('/')));
        }
        [_, argv @ .., "*"] if !argv.is_empty() && !argv.contains(&"*") => {
            rule.argv = argv
                .iter()
                .map(|word| (*word).to_string())
                .chain(["*".to_string()])
                .collect();
        }
        _ => return Err(USE),
    }
    Ok(rule)
}

/// `/reasoning [minimal|low|medium|high|xhigh|max|default | show|hide|full] [--save]`.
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
                            "Use: /reasoning [minimal|low|medium|high|xhigh|max|default | show|hide|full] [--save]",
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
        _ => text(
            "Use: /reasoning [minimal|low|medium|high|xhigh|max|default | show|hide|full] [--save]",
        ),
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

/// The service tier `/fast WORD` asks for, given the current one: `on` is
/// `fast` for Anthropic and `priority` elsewhere, `off` the provider's
/// standard tier, nothing toggles, and any other word is a tier name.
pub fn next_service_tier(
    provider: &str,
    current: Option<&str>,
    word: Option<&str>,
) -> Result<Option<String>, String> {
    let fast = if matches!(provider, "anthropic" | "bedrock" | "vertex") {
        "fast"
    } else {
        "priority"
    };
    Ok(match word {
        None if current.is_some() => None,
        None | Some("on") => Some(fast.to_string()),
        Some("off" | "standard" | "default") => None,
        Some(tier @ ("fast" | "priority" | "flex" | "auto")) => Some(tier.to_string()),
        Some(other) => {
            return Err(format!(
            "Use: /fast [on|off|priority|flex|auto|fast|status] [--save] ('{other}' is not a tier)"
        ))
        }
    })
}

/// `/fast [on|off|TIER|status] [--save]`: the provider's faster service tier
/// (`[provider] service_tier`) for this conversation, toggled with no word.
pub async fn fast(chat: &mut Chat, _name: &str, argument: &str) -> Outcome {
    let words: Vec<&str> = argument.split_whitespace().collect();
    let (words, save) = save_flag(&words);
    let current = chat.config.provider.service_tier.clone();
    if words.first() == Some(&"status") {
        return text(format!(
            "Service tier: {}.",
            current.as_deref().unwrap_or("the provider's standard one")
        ));
    }
    let tier = match next_service_tier(
        &chat.config.llm_provider,
        current.as_deref(),
        words.first().copied(),
    ) {
        Ok(tier) => tier,
        Err(error) => return text(error),
    };
    let mut next = chat.config.clone();
    next.provider.service_tier = tier.clone();
    if crate::providers::provider_from_config(&next).is_none() {
        return text("/fast: the provider cannot be set up again; nothing was changed.");
    }
    crate::providers::register_providers(&chat.kernel, &next);
    if let Err(error) = chat
        .kernel
        .set_agent_provider(chat.thread, &next.llm_provider)
    {
        return text(format!("/fast: {error}"));
    }
    chat.config = next;
    let kept = if save {
        match chat.session.lock().config_path.clone() {
            Some(path) => match write_provider_key(&path, "service_tier", tier.as_deref()) {
                Ok(()) => format!(" Saved to {}.", path.display()),
                Err(error) => format!(" Not saved: {error}"),
            },
            None => " Not saved: this session has no configuration file.".to_string(),
        }
    } else {
        String::new()
    };
    text(format!(
        "Service tier: {} for this conversation.{kept}",
        tier.as_deref().unwrap_or("the provider's standard one")
    ))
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
                                &chat.config.project_instructions,
                                crate::run_flags::prompt_notes(&chat.config, "cli", None),
                            )
                            .await,
                        );
                    }
                    Err(error) => shown.push(format!("config: not reloaded: {error}")),
                }
            }
            // Unchanged servers keep their connections.
            "mcp" => shown.push(
                match chat.kernel.reload_mcp(chat.config.mcp.clone()).await {
                    Ok(report) => format!("mcp: {}", crate::mcp_chat::reloaded(Some(report))),
                    Err(error) => format!("mcp: {error}"),
                },
            ),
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

/// `/curator [status|run|pause|resume|pin NAME|unpin NAME|archive NAME|consolidate]`.
pub fn curator(chat: &mut Chat, words: &[&str]) -> Outcome {
    let config = chat.kernel.context_manager.skill_config();
    let hub = || -> Result<crate::skill_hub::Hub, String> {
        Ok(crate::skill_hub::Hub {
            store: kernel::skills::SkillStore::from_store(chat.kernel.context_manager.clone()),
            tenant: kernel::context::DEFAULT_TENANT.to_string(),
            settings: crate::skill_hub::HubSettings::load()?,
            data_dir: chat.config.data_dir.clone(),
        })
    };
    match words {
        [] | ["status"] => text(format!(
            "The curator is {}. Skills the agent wrote go stale after {} day(s) without use and are archived after {}; using one makes it active again. Skills you installed, trusted or pinned are never touched. /curator run does the upkeep now; pause, resume, pin NAME, unpin NAME, archive NAME and consolidate are the other actions.",
            if config.curator { "running" } else { "paused" },
            config.stale_after_days, config.archive_after_days
        )),
        ["run"] => match chat.kernel.maintain_skills() {
            Ok((_, (stale, archived, reactivated))) => text(format!(
                "Upkeep done: {stale} skill(s) now stale, {archived} archived, {reactivated} active again."
            )),
            Err(error) => text(format!("/curator: {error}")),
        },
        ["consolidate"] => match hub().and_then(|hub| hub.consolidation_candidates()) {
            Ok(pairs) => match crate::skill_hub::consolidation_prompt(&pairs) {
                Some(prompt) => Outcome {
                    lines: vec![format!("{} overlapping pair(s); the model merges them with skill_manage.", pairs.len())],
                    effect: Effect::Turn(prompt),
                },
                None => text("No skills the agent wrote overlap enough to merge."),
            },
            Err(error) => text(format!("/curator: {error}")),
        },
        _ => match hub().and_then(|hub| hub.curator(words)) {
            Ok(value) => text(value.to_string()),
            Err(error) => text(format!("/curator: {error}")),
        },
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

    #[test]
    fn fast_toggles_the_providers_faster_tier() {
        assert_eq!(
            next_service_tier("anthropic", None, None),
            Ok(Some("fast".into()))
        );
        assert_eq!(next_service_tier("anthropic", Some("fast"), None), Ok(None));
        assert_eq!(
            next_service_tier("openai", None, Some("on")),
            Ok(Some("priority".into()))
        );
        assert_eq!(
            next_service_tier("openai", Some("priority"), Some("flex")),
            Ok(Some("flex".into()))
        );
        assert_eq!(
            next_service_tier("openai", Some("flex"), Some("off")),
            Ok(None)
        );
        assert!(next_service_tier("openai", None, Some("turbo")).is_err());
    }

    #[test]
    fn the_a_key_keeps_the_exact_call_for_its_workspace_only() {
        let directory = tempfile::tempdir().unwrap();
        let here = directory.path();
        // Nothing to keep without a digest or a workspace.
        assert!(exact_rule(Some(here), "run_command", "").is_err());
        assert!(exact_rule(None, "run_command", "sha256:1").is_err());
        let rule = exact_rule(Some(here), "run_command", "sha256:1").unwrap();
        let facts = |digest, workspace: &str| {
            rule.covers(&kernel::approvals::CallFacts {
                tool: "run_command",
                arguments: &serde_json::Value::Null,
                digest,
                workspace: Some(workspace),
            })
        };
        let key = workspace_key(here);
        assert!(facts("sha256:1", &key));
        assert!(!facts("sha256:2", &key));
        assert!(!facts("sha256:1", "/elsewhere"));
    }

    #[test]
    fn a_prefix_rule_needs_an_explicit_wildcard() {
        let directory = tempfile::tempdir().unwrap();
        let here = Some(directory.path());
        for refused in [
            &["run_command", "git", "status"][..],
            &["run_command", "*"],
            &["run_command", "git", "*", "x", "*"],
            &["write_file", "path", ".."],
            &["write_file", "path", "."],
            &["write_file", "path", "/etc"],
            &["write_file", "path", "C:\\x"],
            &[],
        ] {
            assert!(allow_rule(here, refused).is_err(), "{refused:?}");
        }
        assert!(allow_rule(None, &["run_command", "git", "*"]).is_err());
        let git = allow_rule(here, &["run_command", "git", "status", "*"]).unwrap();
        assert_eq!(git.argv, ["git", "status", "*"]);
        assert_eq!(git.workspace, Some(workspace_key(directory.path())));
        let src = allow_rule(here, &["write_file", "path", "src"]).unwrap();
        assert_eq!(src.path.as_deref(), Some("src/*"));
        // The kept prefix covers its own words, never an escalation, another
        // working directory or a background job.
        let key = workspace_key(directory.path());
        let covers = |arguments: serde_json::Value| {
            git.covers(&kernel::approvals::CallFacts {
                tool: "run_command",
                arguments: &arguments,
                digest: "",
                workspace: Some(&key),
            })
        };
        assert!(covers(
            serde_json::json!({"command": "git", "args": ["status", "-s"]})
        ));
        assert!(!covers(
            serde_json::json!({"command": "git", "args": ["statusx"]})
        ));
        assert!(!covers(
            serde_json::json!({"command": "git", "args": ["status"], "cwd": "sub"})
        ));
        assert!(!covers(
            serde_json::json!({"command": "git", "args": ["status"], "background": true})
        ));
        assert!(!covers(
            serde_json::json!({"command": "git", "args": ["status"], "escalation": {"network": true}})
        ));
    }
}
