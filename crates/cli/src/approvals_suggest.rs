//! `starlings approvals suggest`: always-allow rules for the calls that
//! were approved again and again, read from saved conversations.

use std::collections::{BTreeMap, BTreeSet};

use kernel::approvals::{AllowRule, ApprovalSettings, CallFacts};
use kernel::connector::StandardMessage;
use serde_json::Value;

const USAGE: &str = "\
Usage:
  starlings approvals suggest [--min N] [--days D] [--apply]
                     Rules for calls that needed approval and ran at least N times
                     (default 3) in the last D days (default 30). --apply adds them to
                     [approvals] always_allow; without it nothing changes.";

/// Commands never suggested: a rule for them would allow too much.
const NEVER: &[&str] = &[
    "rm", "sudo", "su", "dd", "mkfs", "chmod", "chown", "curl", "wget", "sh", "bash", "zsh",
    "eval", "kill", "pkill", "shutdown", "reboot",
];

/// One suggested rule and how many past calls it covers.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub rule: AllowRule,
    pub calls: usize,
}

/// The rule a call would be covered by: `COMMAND SUBCOMMAND *` for
/// commands, `DIRECTORY/*` for file tools; `None` for what is never
/// suggested.
pub fn rule_for(tool: &str, arguments: &Value) -> Option<AllowRule> {
    if let Some(command) = arguments.get("command").and_then(Value::as_str) {
        let program = command.rsplit('/').next().unwrap_or(command);
        if NEVER.contains(&program) || command.contains(char::is_whitespace) {
            return None;
        }
        let mut argv = vec![command.to_string()];
        if let Some(first) = arguments
            .get("args")
            .and_then(Value::as_array)
            .and_then(|args| args.first())
            .and_then(Value::as_str)
            .filter(|first| !first.starts_with('-') && !first.contains('/'))
        {
            argv.push(first.to_string());
        }
        argv.push("*".into());
        return Some(AllowRule {
            tool: tool.into(),
            argv,
            ..AllowRule::default()
        });
    }
    let path = arguments.get("path").and_then(Value::as_str)?;
    let directory = std::path::Path::new(path).parent()?.to_string_lossy();
    if directory.is_empty() || directory.starts_with(['/', '\\']) || directory.contains("..") {
        return None;
    }
    Some(AllowRule {
        tool: tool.into(),
        path: Some(format!("{directory}/*")),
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
        lines.push("Add them with: starlings approvals suggest --apply".into());
        return Ok(lines);
    }
    settings
        .always_allow
        .extend(found.into_iter().map(|suggestion| suggestion.rule));
    let path = kernel::config::config_file_path();
    crate::slash::settings::save_approvals(&path, &settings)?;
    lines.push(format!(
        "Added to [approvals] always_allow in {}.",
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
    fn repeated_approved_calls_become_rules_and_risky_or_refused_ones_do_not() {
        let mut messages = Vec::new();
        for index in 0..3 {
            let id = format!("t{index}");
            messages.push(call(
                &id,
                "run_command",
                json!({"command": "cargo", "args": ["test", "-p", "x"]}),
            ));
            messages.push(result(&id, "ok"));
            let id = format!("r{index}");
            messages.push(call(
                &id,
                "run_command",
                json!({"command": "rm", "args": ["-rf", "target"]}),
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
                ("write_file path docs/*".to_string(), 2)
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
        assert!(rule_for("write_file", &json!({"path": "/etc/passwd"})).is_none());
        assert!(rule_for("run_command", &json!({"command": "sudo"})).is_none());
    }
}
