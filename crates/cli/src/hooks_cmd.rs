//! `starlings hooks`: list the configured hooks and every event, run the
//! hooks of one event with a sample payload, and check that they can run.
//!
//! Hooks are operator configuration (`[[hooks]]`, docs/HOOKS.md); only
//! `revoke` changes it, by removing entries.

use std::path::PathBuf;
use std::sync::Arc;

use kernel::config::Config;
use kernel::hooks::{HookContext, HookEvent, HookPower, HookSpec};
use kernel::AgentKernelImpl;
use serde_json::{json, Value};
use starlings_i18n::t;

/// Usage of `starlings hooks`.
pub const USAGE: &str = "Usage: starlings hooks [--config PATH] [--json] COMMAND

Commands:
  list                         configured hooks
  events                       every event a hook can run for
  test EVENT [--tool NAME] [--payload JSON]
                               run the hooks of EVENT now and show each reply
  doctor                       check that every hook can run
  revoke HOOK [--workspace DIR]
                               remove the hooks named HOOK (or with that command
                               or URL) from the configuration, or from DIR's
                               .starlings/hooks.toml; running processes drop them
                               within seconds (hooks_auto_reload)

Hooks are configured in `[[hooks]]` tables (docs/HOOKS.md).";

fn target(spec: &HookSpec) -> String {
    spec.url.clone().unwrap_or_else(|| spec.command.join(" "))
}

fn waits(spec: &HookSpec) -> bool {
    spec.event.power() != HookPower::Observe
        || spec.blocking.unwrap_or(spec.event.blocks_by_default())
}

fn name(spec: &HookSpec, index: usize) -> String {
    spec.name
        .clone()
        .unwrap_or_else(|| format!("operator-{index}"))
}

fn power(event: HookEvent) -> &'static str {
    match event.power() {
        HookPower::Gate => "deny (fails closed)",
        HookPower::Decide => "deny or add context",
        HookPower::Note => "add a note",
        HookPower::Observe => "observe",
    }
}

/// The configured hooks, one line each.
pub fn list_lines(config: &Config) -> Vec<String> {
    if config.hooks.is_empty() {
        return vec![
            t!("No hooks. Add a [[hooks]] table to the configuration (docs/HOOKS.md); `starlings hooks events` lists the events.").into(),
        ];
    }
    let mut lines: Vec<String> = config
        .hooks
        .iter()
        .enumerate()
        .map(|(index, spec)| {
            format!(
                "{:<20} {:<22} {:<10} {}{}",
                name(spec, index),
                spec.event.as_str(),
                if waits(spec) {
                    t!("waits")
                } else {
                    t!("background")
                },
                spec.tool
                    .as_ref()
                    .map(|tool| format!("[{tool}] "))
                    .unwrap_or_default(),
                target(spec),
            )
        })
        .collect();
    if config.allow_workspace_hooks {
        lines.push(t!("Workspace hooks (.starlings/hooks.toml) are also honoured.").into());
    }
    lines
}

fn list_json(config: &Config) -> Value {
    json!({
        "allow_workspace_hooks": config.allow_workspace_hooks,
        "hooks": config.hooks.iter().enumerate().map(|(index, spec)| json!({
            "name": name(spec, index),
            "event": spec.event.as_str(),
            "tool": spec.tool,
            "kind": if spec.url.is_some() { "url" } else { "command" },
            "target": target(spec),
            "blocking": waits(spec),
            "timeout_ms": spec.timeout_ms,
        })).collect::<Vec<_>>(),
    })
}

fn events_json() -> Value {
    json!(HookEvent::ALL
        .iter()
        .map(|event| json!({
            "event": event.as_str(),
            "family": event.family(),
            "when": event.summary(),
            "reply": power(*event),
            "waits_by_default": event.blocks_by_default(),
            "tool_matcher": event.is_tool_event(),
        }))
        .collect::<Vec<_>>())
}

/// A kernel with the configuration's hooks and sandbox settings on a
/// scratch data directory, so a test run never touches the real store.
fn scratch_kernel(config: &Config) -> Result<(Arc<AgentKernelImpl>, tempfile::TempDir), String> {
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut config = config.clone();
    config.data_dir = scratch.path().to_path_buf();
    config.mcp = Default::default();
    let kernel = AgentKernelImpl::from_config(&config).map_err(|error| error.to_string())?;
    Ok((Arc::new(kernel), scratch))
}

async fn test(config: &Config, args: &[String], as_json: bool) -> Result<i32, String> {
    let mut args = args.to_vec();
    let tool = take_option(&mut args, "--tool")?;
    let payload = take_option(&mut args, "--payload")?;
    let [event] = args.as_slice() else {
        return Err(t!("`test` takes one EVENT").into());
    };
    let event = HookEvent::parse(event).ok_or_else(|| {
        t!(
            "unknown event `{event}`; see `starlings hooks events`",
            event = event
        )
    })?;
    let mut details = match payload {
        Some(text) => serde_json::from_str::<Value>(&text)
            .ok()
            .filter(Value::is_object)
            .ok_or(t!("--payload must be one JSON object"))?,
        None => json!({ "test": true }),
    };
    if let (Some(tool), Some(object)) = (&tool, details.as_object_mut()) {
        object.entry("tool").or_insert_with(|| json!(tool));
    }
    let (kernel, _scratch) = scratch_kernel(config)?;
    let Some(hooks) = kernel.tool_registry.hook_manager() else {
        println!("{}", t!("No hooks are configured."));
        return Ok(0);
    };
    let context = HookContext {
        agent_id: kernel::AgentId::nil(),
        pid: 0,
        thread_id: None,
        call_id: None,
    };
    let runs = hooks
        .run_all(&context, event, tool.as_deref(), details)
        .await?;
    let failed = runs.iter().filter(|(run, _)| run.detail.is_some()).count();
    if as_json {
        let runs: Vec<Value> = runs
            .iter()
            .map(|(run, reply)| json!({ "run": run, "reply": reply }))
            .collect();
        println!("{}", json!({ "event": event.as_str(), "runs": runs }));
    } else if runs.is_empty() {
        println!(
            "{}",
            t!("No hook is configured for {event}.", event = event.as_str())
        );
    } else {
        for (run, reply) in &runs {
            match (&run.detail, reply) {
                (Some(problem), _) => println!(
                    "{}: {}",
                    run.hook,
                    t!(
                        "failed in {ms} ms: {problem}",
                        ms = run.duration_ms,
                        problem = problem
                    )
                ),
                (None, reply) => println!(
                    "{}: {}",
                    run.hook,
                    t!(
                        "ok in {ms} ms, replied {reply}",
                        ms = run.duration_ms,
                        reply = reply.clone().unwrap_or(Value::Null)
                    )
                ),
            }
        }
    }
    Ok(i32::from(failed > 0))
}

/// What is wrong with the configured hooks; empty when nothing is.
pub fn problems(config: &Config) -> Vec<String> {
    let mut problems = Vec::new();
    if let Err(error) = kernel::hooks::validate_hooks(&config.hooks) {
        problems.push(error);
    }
    let commands = config
        .hooks
        .iter()
        .filter(|spec| spec.url.is_none())
        .count();
    if commands > 0 || config.allow_workspace_hooks {
        if let Some(reason) = sandbox_problem(config) {
            problems.push(t!(
                "{commands} command hook(s) cannot run: {reason}. A pre_tool_use hook that cannot run denies its calls; `url` hooks are not affected.",
                commands = commands,
                reason = reason
            ));
        }
    }
    problems
}

#[cfg(target_os = "linux")]
fn sandbox_problem(config: &Config) -> Option<String> {
    kernel::process_sandbox::availability(&config.sandbox.resolved(&config.data_dir))
        .err()
        .map(|reason| reason.to_string())
}

#[cfg(not(target_os = "linux"))]
fn sandbox_problem(_config: &Config) -> Option<String> {
    Some(t!("command hooks run only in the Linux process sandbox").into())
}

/// Whether the `[[hooks]]` entry `table` is the hook `which`: its name,
/// its command (joined by spaces or its program alone) or its URL.
fn is_hook(table: &toml_edit::Table, which: &str) -> bool {
    let text = |key: &str| table.get(key).and_then(|item| item.as_str());
    let command: Vec<&str> = table
        .get("command")
        .and_then(|item| item.as_array())
        .map(|array| array.iter().filter_map(|value| value.as_str()).collect())
        .unwrap_or_default();
    text("name") == Some(which)
        || text("url") == Some(which)
        || (!command.is_empty() && (command.join(" ") == which || command[..1] == [which]))
}

/// Remove the hooks `which` names from the TOML file at `path`; how many.
pub fn revoke(path: &std::path::Path, which: &str) -> Result<usize, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let Some(hooks) = document
        .get_mut("hooks")
        .and_then(|item| item.as_array_of_tables_mut())
    else {
        return Ok(0);
    };
    let before = hooks.len();
    hooks.retain(|table| !is_hook(table, which));
    let removed = before - hooks.len();
    if removed > 0 {
        if hooks.is_empty() {
            document.remove("hooks");
        }
        kernel::config::write_owner_only_atomic(path, document.to_string().as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(removed)
}

fn take_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    let Some(at) = args.iter().position(|arg| arg == flag) else {
        return Ok(None);
    };
    if at + 1 >= args.len() {
        return Err(t!("{flag} needs a value", flag = flag));
    }
    args.remove(at);
    Ok(Some(args.remove(at)))
}

/// Run `starlings hooks ...` (`argv[0]` is the program, `argv[1]` is `hooks`).
pub async fn run(argv: &[String]) -> i32 {
    let mut args: Vec<String> = argv.iter().skip(2).cloned().collect();
    let config_path = match take_option(&mut args, "--config") {
        Ok(path) => path.map(PathBuf::from),
        Err(error) => {
            eprintln!("starlings hooks: {error}\n\n{USAGE}");
            return 2;
        }
    };
    let as_json = match args.iter().position(|arg| arg == "--json") {
        Some(at) => {
            args.remove(at);
            starlings_i18n::use_english();
            true
        }
        None => false,
    };
    let command = args.first().cloned().unwrap_or_else(|| "list".into());
    if matches!(command.as_str(), "help" | "--help" | "-h") {
        println!("{USAGE}");
        return 0;
    }
    if command == "events" {
        if as_json {
            println!("{}", events_json());
        } else {
            for event in HookEvent::ALL {
                println!(
                    "{:<24} {:<9} {:<20} {}",
                    event.as_str(),
                    event.family(),
                    starlings_i18n::tr(power(event)),
                    event.summary()
                );
            }
        }
        return 0;
    }
    let path = config_path.unwrap_or_else(kernel::config::config_file_path);
    if command == "revoke" {
        let mut rest = args[1..].to_vec();
        let file = match take_option(&mut rest, "--workspace") {
            Ok(Some(dir)) => PathBuf::from(dir).join(kernel::hooks::WORKSPACE_HOOKS_FILE),
            Ok(None) => path.clone(),
            Err(error) => {
                eprintln!("starlings hooks: {error}");
                return 2;
            }
        };
        let [which] = rest.as_slice() else {
            eprintln!(
                "starlings hooks: `revoke` takes one HOOK (a name, command or URL)\n\n{USAGE}"
            );
            return 2;
        };
        return match revoke(&file, which) {
            Ok(0) => {
                eprintln!("starlings hooks: no hook `{which}` in {}", file.display());
                1
            }
            Ok(count) => {
                if as_json {
                    println!("{}", json!({ "revoked": count, "file": file }));
                } else {
                    println!(
                        "Revoked {count} hook(s) from {}. Running processes stop them within seconds.",
                        file.display()
                    );
                }
                0
            }
            Err(error) => {
                eprintln!("starlings hooks: {error}");
                1
            }
        };
    }
    let config = match Config::try_load_from(&path) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings hooks: {error}");
            return 1;
        }
    };
    match command.as_str() {
        "list" => {
            if as_json {
                println!("{}", list_json(&config));
            } else {
                for line in list_lines(&config) {
                    println!("{line}");
                }
            }
            0
        }
        "test" => match test(&config, &args[1..], as_json).await {
            Ok(code) => code,
            Err(error) => {
                eprintln!("starlings hooks: {error}");
                2
            }
        },
        "doctor" => {
            let problems = problems(&config);
            if as_json {
                println!(
                    "{}",
                    json!({ "hooks": config.hooks.len(), "problems": problems })
                );
            } else if problems.is_empty() {
                println!(
                    "{}",
                    t!(
                        "{count} hook(s) configured; all can run.",
                        count = config.hooks.len()
                    )
                );
            } else {
                for problem in &problems {
                    println!("{}", t!("problem: {problem}", problem = problem));
                }
            }
            i32::from(!problems.is_empty())
        }
        other => {
            eprintln!(
                "starlings hooks: {}\n\n{USAGE}",
                t!("unknown command `{command}`", command = other)
            );
            2
        }
    }
}
