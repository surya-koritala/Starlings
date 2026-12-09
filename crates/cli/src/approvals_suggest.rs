//! `starlings approvals suggest`: always-allow rules for the calls that
//! were approved again and again, read from saved conversations.

use std::collections::{BTreeMap, BTreeSet};

use kernel::approvals::{AllowRule, ApprovalSettings, CallFacts};
use kernel::connector::StandardMessage;
use serde_json::Value;

const USAGE: &str = "\
Usage:
  starlings approvals suggest [--min N] [--days D] [--apply [--yes]]
                     Rules for calls that needed approval and ran at least N times
                     (default 3) in the last D days (default 30). A rule covers exactly
                     the words seen, except the subcommands of build and test tools
                     (cargo test, npm run SCRIPT, go test, ...). --apply asks for each
                     rule before adding it to [approvals] always_allow; --yes adds all.";

/// One suggested rule and how many past calls it covers.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub rule: AllowRule,
    pub calls: usize,
}

/// The only commands a rule may widen past what was seen: the program, the
/// words that must match (`?`: any word that is not an option or a path),
/// then `*`. `npm run build` widens to `npm run build *`; every other call
/// gets an exact rule for the words seen.
const WIDENABLE: &[(&str, &[&str])] = &[
    ("cargo", &["test"]),
    ("cargo", &["check"]),
    ("cargo", &["clippy"]),
    ("cargo", &["fmt"]),
    ("cargo", &["build"]),
    ("go", &["test"]),
    ("go", &["vet"]),
    ("go", &["build"]),
    ("npm", &["test"]),
    ("npm", &["run", "?"]),
    ("pnpm", &["test"]),
    ("pnpm", &["run", "?"]),
    ("yarn", &["test"]),
    ("yarn", &["run", "?"]),
];

/// The rule a call would be covered by. A command gets an exact rule for
/// the words seen, widened with `*` only for the subcommands in
/// [`WIDENABLE`]; a file tool gets an exact path rule. `None` for calls a
/// rule should not cover: non-text arguments, a literal `*` word, paths
/// outside the workspace, and the protected workspace entries (`.git`,
/// `.env`, `.starlings`, ...).
pub fn rule_for(tool: &str, arguments: &Value) -> Option<AllowRule> {
    if let Some(command) = arguments.get("command").and_then(Value::as_str) {
        if command.is_empty() || command.contains(char::is_whitespace) {
            return None;
        }
        let mut words = vec![command.to_string()];
        for argument in arguments
            .get("args")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            words.push(argument.as_str()?.to_string());
        }
        if words.iter().any(|word| word == "*") {
            return None;
        }
        let widened = WIDENABLE.iter().find_map(|(program, fixed)| {
            if *program != command || words.len() <= fixed.len() {
                return None;
            }
            fixed
                .iter()
                .zip(&words[1..])
                .all(|(fixed, word)| {
                    (*fixed == "?" && !word.starts_with('-') && !word.contains('/'))
                        || fixed == word
                })
                .then(|| {
                    let mut argv = words[..=fixed.len()].to_vec();
                    argv.push("*".into());
                    argv
                })
        });
        return Some(AllowRule {
            tool: tool.into(),
            argv: widened.unwrap_or(words),
            ..AllowRule::default()
        });
    }
    let path = arguments.get("path").and_then(Value::as_str)?;
    let relative = std::path::Path::new(path);
    if relative.is_absolute() || path.contains("..") || path.starts_with('\\') {
        return None;
    }
    let protected = relative.components().any(|part| {
        kernel::process_sandbox::PROTECTED_WORKSPACE_PATHS
            .contains(&part.as_os_str().to_string_lossy().as_ref())
    });
    (!protected).then(|| AllowRule {
        tool: tool.into(),
        path: Some(path.trim_start_matches("./").to_string()),
        ..AllowRule::default()
    })
}

/// Rules for the calls of `conversations` to tools in `needs_approval`
/// that ran (their result is not a refusal), at least `min` calls each,
/// that `settings` does not already allow; most calls first.
pub fn suggest(
    conversations: &[Vec<StandardMessage>],
    needs_approval: &BTreeSet<String>,
    settings: &ApprovalSettings,
    min: usize,
) -> Vec<Suggestion> {
    let mut counts: BTreeMap<String, Suggestion> = BTreeMap::new();
    for messages in conversations {
        let refused: BTreeSet<&str> = messages
            .iter()
            .filter(|message| message.role == "tool" && message.content.contains("denied"))
            .filter_map(|message| message.tool_call_id.as_deref())
            .collect();
        for call in messages
            .iter()
            .flat_map(|message| message.tool_calls.iter().flatten())
            .filter(|call| needs_approval.contains(&call.name))
            .filter(|call| !refused.contains(call.id.as_str()))
        {
            let digest = kernel::conversation::arguments_digest(&call.arguments.to_string());
            let facts = CallFacts {
                tool: &call.name,
                arguments: &call.arguments,
                digest: &digest,
                workspace: None,
            };
            if settings.allowed(&facts).is_some() {
                continue;
            }
            if let Some(rule) = rule_for(&call.name, &call.arguments) {
                counts
                    .entry(rule.describe())
                    .or_insert(Suggestion { rule, calls: 0 })
                    .calls += 1;
            }
        }
    }
    let mut found: Vec<Suggestion> = counts
        .into_values()
        .filter(|suggestion| suggestion.calls >= min.max(1))
        .collect();
    found.sort_by_key(|suggestion| std::cmp::Reverse(suggestion.calls));
    found
}

/// The rules to add: all of them with `all`, else those answered `y`, one
/// question per rule.
pub fn choose(
    found: Vec<Suggestion>,
    all: bool,
    input: &mut dyn std::io::BufRead,
    out: &mut dyn std::io::Write,
) -> Vec<AllowRule> {
    found
        .into_iter()
        .filter(|suggestion| {
            if all {
                return true;
            }
            let _ = write!(
                out,
                "Always allow {} ({} past calls)? [y/N] ",
                suggestion.rule.describe(),
                suggestion.calls
            );
            let _ = out.flush();
            let mut answer = String::new();
            input.read_line(&mut answer).is_ok() && matches!(answer.trim(), "y" | "Y" | "yes")
        })
        .map(|suggestion| suggestion.rule)
        .collect()
}

fn number(args: &[String], name: &str, default: usize) -> Result<usize, String> {
    match args.iter().position(|argument| argument == name) {
        None => Ok(default),
        Some(index) => args
            .get(index + 1)
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| format!("{name} needs a number")),
    }
}

async fn suggestions(args: &[String]) -> Result<Vec<String>, String> {
    let (min, days) = (number(args, "--min", 3)?, number(args, "--days", 30)?);
    let store = crate::sessions_cmd::Store::open()?;
    let since = (chrono::Utc::now() - chrono::Duration::days(days as i64)).to_rfc3339();
    let conversations: Vec<Vec<StandardMessage>> =
        crate::sessions_cmd::entries(&store.kernel, &store.hub)
            .await
            .iter()
            .filter(|entry| entry.updated >= since)
            .map(|entry| crate::sessions_cmd::messages(&store.kernel, entry))
            .collect();
    let needs_approval: BTreeSet<String> = store
        .kernel
        .tool_registry
        .security_catalog()
        .into_iter()
        .filter(|(_, security)| security.approval_policy != kernel::tools::ApprovalPolicy::None)
        .map(|(name, _)| name)
        .collect();
    let mut settings = store.config.effective_approvals();
    let found = suggest(&conversations, &needs_approval, &settings, min);
    if found.is_empty() {
        return Ok(vec![format!(
            "No call that needed approval ran {min} or more times in the last {days} days without a rule."
        )]);
    }
    let mut lines: Vec<String> = found
        .iter()
        .map(|suggestion| format!("  {:>4}x  {}", suggestion.calls, suggestion.rule.describe()))
        .collect();
    if !args.iter().any(|argument| argument == "--apply") {
        lines.push(
            "Add them with: starlings approvals suggest --apply (asks for each; --yes adds all)"
                .into(),
        );
        return Ok(lines);
    }
    let all = args.iter().any(|argument| argument == "--yes");
    let stdin = std::io::stdin();
    let chosen = choose(found, all, &mut stdin.lock(), &mut std::io::stderr());
    if chosen.is_empty() {
        lines.push("No rule was added.".into());
        return Ok(lines);
    }
    let count = chosen.len();
    settings.always_allow.extend(chosen);
    let path = kernel::config::config_file_path();
    crate::slash::settings::save_approvals(&path, &settings)?;
    lines.push(format!(
        "Added {count} rule(s) to [approvals] always_allow in {}.",
        path.display()
    ));
    Ok(lines)
}

/// Run `starlings approvals suggest ARGS`.
pub async fn run(args: &[String]) -> i32 {
    if args
        .iter()
        .any(|argument| argument == "-h" || argument == "--help")
    {
        println!("{USAGE}");
        return 0;
    }
    match suggestions(args).await {
        Ok(lines) => {
            lines.iter().for_each(|line| println!("{line}"));
            0
        }
        Err(error) => {
            eprintln!("starlings approvals suggest: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::connector::ToolCall;
    use serde_json::json;

    fn call(id: &str, tool: &str, arguments: Value) -> StandardMessage {
        let mut message = StandardMessage::assistant(String::new());
        message.tool_calls = Some(vec![ToolCall {
            id: id.into(),
            name: tool.into(),
            arguments,
            malformed: None,
        }]);
        message
    }

    fn result(id: &str, text: &str) -> StandardMessage {
        let mut message = StandardMessage::user(text.to_string());
        message.role = "tool".into();
        message.tool_call_id = Some(id.into());
        message
    }

    #[test]
    fn repeated_approved_calls_become_rules_and_refused_ones_do_not() {
        let mut messages = Vec::new();
        for index in 0..3 {
            let id = format!("t{index}");
            messages.push(call(
                &id,
                "run_command",
                json!({"command": "cargo", "args": ["test", "-p", "x"]}),
            ));
            messages.push(result(&id, "ok"));
            let id = format!("w{index}");
            messages.push(call(
                &id,
                "write_file",
                json!({"path": "docs/a.md", "content": "x"}),
            ));
            messages.push(result(
                &id,
                if index == 0 {
                    "Tool 'write_file' denied by kernel: no"
                } else {
                    "ok"
                },
            ));
            let id = format!("g{index}");
            messages.push(call(&id, "git_status", json!({})));
        }
        let needs: BTreeSet<String> = ["run_command", "write_file"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let found = suggest(&[messages.clone()], &needs, &ApprovalSettings::default(), 2);
        let described: Vec<(String, usize)> = found
            .iter()
            .map(|suggestion| (suggestion.rule.describe(), suggestion.calls))
            .collect();
        assert_eq!(
            described,
            vec![
                ("run_command cargo test *".to_string(), 3),
                ("write_file path docs/a.md".to_string(), 2)
            ]
        );
        let mut settings = ApprovalSettings::default();
        settings.always_allow.push(found[0].rule.clone());
        let again = suggest(&[messages], &needs, &settings, 2);
        assert_eq!(
            again.len(),
            1,
            "a call a rule already covers is not suggested again"
        );
    }

    #[test]
    fn only_build_and_test_subcommands_are_widened_and_protected_paths_get_no_rule() {
        let argv = |arguments: Value| rule_for("run_command", &arguments).map(|rule| rule.argv);
        let words =
            |list: &[&str]| Some(list.iter().map(|word| word.to_string()).collect::<Vec<_>>());
        for exec in [
            "python", "node", "npx", "env", "xargs", "find", "git", "ssh", "docker", "make", "tar",
            "sh", "rm",
        ] {
            assert_eq!(
                argv(json!({"command": exec, "args": ["run", "x"]})),
                words(&[exec, "run", "x"]),
                "{exec} is never widened"
            );
        }
        assert_eq!(
            argv(json!({"command": "cargo", "args": ["--version"]})),
            words(&["cargo", "--version"])
        );
        assert_eq!(
            argv(json!({"command": "npm", "args": ["run", "./x"]})),
            words(&["npm", "run", "./x"])
        );
        assert_eq!(
            argv(json!({"command": "npm", "args": ["run", "build", "--", "-w"]})),
            words(&["npm", "run", "build", "*"])
        );
        assert_eq!(
            argv(json!({"command": "ls", "args": ["*"]})),
            None,
            "a literal * would read as a wildcard"
        );
        for path in [
            ".git/config",
            ".env",
            "src/.starlings/state",
            "/etc/passwd",
            "../x",
        ] {
            assert!(
                rule_for("write_file", &json!({"path": path})).is_none(),
                "{path}"
            );
        }
        let all = vec![
            Suggestion {
                rule: rule_for("write_file", &json!({"path": "a.md"})).unwrap(),
                calls: 3
            };
            2
        ];
        let mut shown = Vec::new();
        assert_eq!(
            choose(all.clone(), false, &mut "y\nn\n".as_bytes(), &mut shown).len(),
            1
        );
        assert!(String::from_utf8(shown)
            .unwrap()
            .contains("Always allow write_file path a.md"));
        assert_eq!(
            choose(all, true, &mut "".as_bytes(), &mut Vec::new()).len(),
            2
        );
    }
}
