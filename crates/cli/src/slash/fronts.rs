//! Commands that front something with a command line of its own
//! (`starlings skill`, `mcp`, `jobs`, `profile`, `update`, `gateway`), an
//! [`Extension`](super::ext::Extension) built elsewhere, or a name the
//! person defined: a quick command, a skill bundle, a skill.

use std::time::Duration;

use super::ext::{self, Feature};
use super::{host, lines, text, turn};
use crate::commands::{Chat, Effect, Outcome};

/// Run `starlings ARGS` and return what it printed.
async fn starlings(chat: &Chat, args: &[&str]) -> Vec<String> {
    let program = chat
        .session
        .lock()
        .starlings_program
        .clone()
        .unwrap_or_else(host::starlings_program);
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    match host::run(
        &program,
        &args,
        chat.workspace.as_deref(),
        Duration::from_secs(300),
    )
    .await
    {
        Ok(ran) => {
            let mut shown: Vec<String> = ran.output.lines().map(str::to_string).collect();
            if ran.timed_out {
                shown.push("[stopped after 300 s]".into());
            } else if !ran.ok() {
                shown.push(format!(
                    "[`starlings {}` ended with {}]",
                    args.first().map_or("", String::as_str),
                    ran.code
                        .map_or_else(|| "a signal".to_string(), |code| format!("status {code}"))
                ));
            }
            if shown.is_empty() {
                shown.push("Done.".into());
            }
            shown
        }
        Err(error) => vec![error],
    }
}

/// Run `name argument` through `feature`'s extension.
pub async fn extension(
    chat: &mut Chat,
    feature: Feature,
    name: &str,
    argument: &str,
    instead: &str,
) -> Outcome {
    let reply = ext::run(
        feature,
        ext::Request {
            kernel: &chat.kernel,
            thread: chat.thread,
            command: name,
            argument,
        },
        instead,
    )
    .await;
    Outcome {
        lines: reply.lines,
        effect: reply.turn.map_or(Effect::None, Effect::Turn),
    }
}
/// `/mcp SUBCOMMAND …`: `starlings mcp …`, then the servers are read again.
pub async fn mcp(chat: &mut Chat, words: &[&str]) -> Outcome {
    let mut args = vec!["mcp"];
    args.extend(words);
    let mut shown = starlings(chat, &args).await;
    if matches!(
        words.first(),
        Some(&("add" | "remove" | "enable" | "disable" | "import" | "login" | "logout"))
    ) {
        shown.extend(super::control::reload(chat, &[]).await.lines);
    }
    lines(shown)
}

/// `/cron …`: `starlings jobs …`.
pub async fn cron(chat: &mut Chat, words: &[&str]) -> Outcome {
    let mut args = vec!["jobs"];
    match words {
        [] => args.push("list"),
        ["create", rest @ ..] => {
            args.push("add");
            args.extend(rest);
        }
        ["run", rest @ ..] => {
            args.push("run-now");
            args.extend(rest);
        }
        ["edit", ..] => {
            return text("A job is changed by removing it and adding it again: /cron remove ID, then /cron add SCHEDULE PROMPT.")
        }
        rest => args.extend(rest),
    }
    let mut shown = starlings(chat, &args).await;
    if words.is_empty() {
        shown.push(
            "Jobs run while `starlings gateway` runs. /cron add \"every 30m\" \"PROMPT\" adds one."
                .into(),
        );
    }
    lines(shown)
}

/// `/backup [snapshot [LABEL] | list | verify NAME | restore NAME]`:
/// snapshots of the database in `DATA_DIR/backups`.
pub async fn backup(chat: &mut Chat, words: &[&str]) -> Outcome {
    let root = chat.config.data_dir.join("backups");
    let named = |name: &str| {
        (!name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
        .then(|| name.to_string())
    };
    match words {
        [] | ["list"] | ["snapshot", "list"] => {
            let mut names: Vec<String> = std::fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            if names.is_empty() {
                return text(format!(
                    "No snapshots in {}. /backup snapshot makes one.",
                    root.display()
                ));
            }
            lines(names.into_iter().map(|name| format!("  {name}")).collect())
        }
        ["snapshot"] | ["snapshot", _] | ["snapshot", "create", _] | ["create"] | ["create", _] => {
            let label = words
                .iter()
                .skip(1)
                .find(|word| **word != "create")
                .copied();
            let name = match label {
                Some(label) => match named(label) {
                    Some(name) => name,
                    None => return text("A snapshot label is letters, digits, - and _."),
                },
                None => chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string(),
            };
            if let Err(error) = std::fs::create_dir_all(&root) {
                return text(format!("/backup: cannot create {}: {error}", root.display()));
            }
            match chat.kernel.context_manager.create_backup(&root, &name) {
                Ok(manifest) => text(format!(
                    "Snapshot {name}: {} bytes, {} in {}. /backup verify {name} checks it.",
                    manifest.byte_count,
                    manifest.sha256.get(..19).unwrap_or(&manifest.sha256),
                    root.join(&name).display()
                )),
                Err(error) => text(format!("/backup: {error}")),
            }
        }
        ["verify", name] | ["snapshot", "verify", name] => match named(name) {
            Some(name) => match kernel::storage::verify_backup(&root.join(&name)) {
                Ok(manifest) => text(format!(
                    "Snapshot {name} is intact: {} bytes, made {}.",
                    manifest.byte_count, manifest.created_at
                )),
                Err(error) => text(format!("Snapshot {name} does not verify: {error}")),
            },
            None => text("Use: /backup verify NAME"),
        },
        ["restore", name] | ["snapshot", "restore", name] => match named(name) {
            Some(name) => text(format!(
                "A snapshot is restored with Starlings stopped. Quit, then run:\n  starlingsctl backup-restore {} {} --confirm-offline",
                root.join(&name).display(),
                kernel::storage::resolve_database_path(&chat.config.data_dir).display()
            )),
            None => text("Use: /backup restore NAME"),
        },
        ["export"] | ["export", _] => match crate::chat_backup::export_bundle(
            &chat.kernel,
            &chat.config,
            words.get(1).map(std::path::Path::new),
        ) {
            Ok(bundle) => text(format!(
                "Exported the installation to {} (a portable bundle; `starlingsctl storage-portable-verify` checks it).",
                bundle.display()
            )),
            Err(error) => text(format!("/backup export: {error}")),
        },
        ["import", path] => {
            match crate::chat_backup::import(&chat.kernel, &chat.hub, &chat.config, path).await {
                Ok(shown) => lines(shown),
                Err(error) => text(format!("/backup import: {error}")),
            }
        }
        _ => text("Use: /backup [snapshot [LABEL] | list | verify NAME | restore NAME | export [DIR] | import FILE|BUNDLE]"),
    }
}

/// `/profile [list | use NAME | create NAME]`.
pub async fn profile(chat: &mut Chat, words: &[&str]) -> Outcome {
    match words {
        [] => {
            let name = std::env::var(kernel::config::PROFILE_ENV)
                .ok()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "default".into());
            let mut shown = vec![
                format!("Profile: {name}"),
                format!("  data  {}", chat.config.data_dir.display()),
            ];
            if let Some(path) = chat.session.lock().config_path.clone() {
                shown.push(format!("  file  {}", path.display()));
            }
            shown
                .push("/profile list shows them; `starlings --profile NAME` starts in one.".into());
            lines(shown)
        }
        ["list"] => lines(starlings(chat, &["profile", "list"]).await),
        ["use" | "create", ..] => {
            let mut args = vec!["profile"];
            args.extend(words);
            let mut shown = starlings(chat, &args).await;
            shown.push(
                "This session stays in its profile; the next `starlings` starts in the new one."
                    .into(),
            );
            lines(shown)
        }
        _ => text("Use: /profile [list | use NAME | create NAME [--clone]]"),
    }
}

/// `/update [--check]`.
pub async fn update(chat: &mut Chat, words: &[&str]) -> Outcome {
    if !words
        .iter()
        .all(|word| matches!(*word, "--check" | "--dry-run"))
    {
        return text("Use: /update [--check]");
    }
    let mut args = vec!["update"];
    args.extend(words);
    let mut shown = starlings(chat, &args).await;
    if words.is_empty() {
        shown.push(
            "This session keeps running the version it started with; restart to use the new one."
                .into(),
        );
    }
    lines(shown)
}

/// `/platforms [list | pause NAME | resume NAME]`.
pub async fn platforms(chat: &mut Chat, words: &[&str], argument: &str) -> Outcome {
    match words {
        [] | ["list"] => lines(starlings(chat, &["gateway", "status"]).await),
        ["pause" | "resume", _] => {
            extension(
                chat,
                Feature::Gateway,
                "/platforms",
                argument,
                "`starlings gateway status` shows the platforms; a platform is stopped by stopping `starlings gateway`.",
            )
            .await
        }
        _ => text("Use: /platforms [list | pause NAME | resume NAME]"),
    }
}

/// `/voice` and `/wake`.
pub async fn voice(chat: &mut Chat, name: &str, words: &[&str], argument: &str) -> Outcome {
    if !matches!(words, [] | ["talk" | "on" | "off" | "tts" | "status"]) {
        return text(if name == "/wake" {
            "Use: /wake [on|off|status]"
        } else {
            "Use: /voice [on|off|tts|status]"
        });
    }
    extension(
        chat,
        Feature::Voice,
        name,
        argument,
        "Type your messages; /prompt opens your editor for long ones.",
    )
    .await
}

/// `/browser [status | connect | disconnect]`.
pub async fn browser(chat: &mut Chat, words: &[&str], argument: &str) -> Outcome {
    match words {
        [] | ["status"] => text(match chat.kernel.browser().availability() {
            Ok(()) => format!(
                "The browser tools use the `{}` backend ([browser] in the configuration) when the agent first needs them.",
                chat.config.browser.backend.as_str()
            ),
            Err(reason) => format!("The browser tools are not available: {reason}"),
        }),
        ["connect" | "disconnect", ..] => {
            extension(
                chat,
                Feature::Browser,
                "/browser",
                argument,
                "The browser tools drive a browser they start themselves ([browser] in the configuration, docs/COMPUTER_CONTROL.md).",
            )
            .await
        }
        _ => text("Use: /browser [status | connect | disconnect]"),
    }
}

/// A name the built-in commands do not know: a quick command, a skill
/// bundle, a command of an extension, or a skill.
pub async fn custom(chat: &mut Chat, name: &str, argument: &str) -> Option<Outcome> {
    let bare = name.trim_start_matches('/');
    if bare.is_empty() {
        return None;
    }
    let settings = chat.session.settings();
    if let Some(quick) = settings.quick_commands.get(bare) {
        let expanded = if quick.contains("{args}") {
            quick.replace("{args}", argument)
        } else if argument.is_empty() {
            quick.clone()
        } else {
            format!("{quick} {argument}")
        };
        return Some(match expanded.strip_prefix('!') {
            Some(command) => super::control::shell(chat, command.trim()).await,
            None => turn(Vec::new(), expanded),
        });
    }
    if let Some(bundle) = settings.bundles.get(bare) {
        let mut shown = Vec::new();
        for skill in bundle {
            match chat
                .hub
                .set_thread_skill(chat.thread, skill.as_str(), None, true)
                .await
            {
                Ok(skill) => shown.push(format!("  {} {} enabled", skill.name, skill.version)),
                Err(error) => shown.push(format!("  {skill}: {}", error.message)),
            }
        }
        return Some(if argument.is_empty() {
            lines(shown)
        } else {
            turn(shown, argument)
        });
    }
    for (feature, extension) in ext::all() {
        if extension
            .commands()
            .iter()
            .any(|(usage, _)| usage.split_whitespace().next() == Some(name))
        {
            return Some(self::extension(chat, feature, name, argument, "").await);
        }
    }
    let skills = chat
        .hub
        .thread_skills(chat.thread)
        .await
        .unwrap_or_default();
    if let Some(skill) = skills
        .iter()
        .find(|skill| skill.name == bare && skill.enabled && skill.visible)
    {
        return Some(turn(
            vec![format!("Using the skill {}.", skill.name)],
            format!(
                "Use the skill `{}`: load it with the skill_load tool and follow it.{}",
                skill.name,
                if argument.is_empty() {
                    String::new()
                } else {
                    format!("\n\n{argument}")
                }
            ),
        ));
    }
    None
}
