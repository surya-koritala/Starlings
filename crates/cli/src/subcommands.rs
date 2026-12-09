//! The `starlings` subcommands that live in this library (`config`,
//! `sessions`, `usage`, `insights`, `worktree`, `completion`, `logs`, ...),
//! their dispatch, and what a run does with its per-run options once a
//! conversation exists.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use harness_server::ConversationHub;
use kernel::config::client::RunSettings;
use kernel::config::Config;
use kernel::conversation::{ConversationError, TurnMode};
use kernel::{AgentId, AgentKernelImpl};

use crate::config_schema::nearest;
use crate::run_flags::{self, Profile};
use crate::session::{run_turn, run_turn_images, Terminal, TurnReport};

/// The commands' part of `starlings --help`.
pub const USAGE: &str = "\
  starlings config get|set|unset|list|edit|path|check|migrate
                                     Every setting (starlings config --help,
                                     docs/CONFIG_REFERENCE.md)
  starlings sessions [list|rename|export|import|delete|prune|archive|pin|stats]
                                     Saved conversations (starlings sessions --help)
  starlings resume [ID|TITLE]        Continue a conversation (the latest without a name)
  starlings usage [--days N] [--account]   Tokens and cost per model; the key's account
  starlings insights [--days N]      Activity: conversations, models, tools, days
  starlings worktree list|prune|restore    Worktrees made by -w
  starlings tools [list|enable|disable]    The tools agents can be offered
  starlings checkpoints [list|stats|clear] File checkpoints of saved conversations
  starlings status [--deep]          Provider, conversations, data and log at a glance
  starlings dump [--show-keys]       The setup as text, for a bug report
  starlings logs [-n N] [-f] [--level L] [--since 1h] [--session ID]
  starlings prompt-size              Bytes of the system prompt and tool definitions
  starlings debug share|delete       A redacted report, kept locally or uploaded
  starlings project create|ls|rm|use Named directories for --in @NAME
  starlings verify [PATH]            Find the project's build and test commands, run them
  starlings lsp [list|check FILE]    Diagnostics from installed language servers
  starlings migrate [AGENT] [--dry-run]    Import from every other agent found here
  starlings skin list|use|set        The chat's colours
  starlings pets list|use|off        The chat's mascot
  starlings secrets onepassword|bitwarden|status
                                     Keys from a password manager ([secrets])
  starlings slack manifest           The Slack app manifest for the gateway
  starlings approvals suggest [--apply]    Always-allow rules from past approvals
  starlings computer-use install|status|doctor|permissions
  starlings desktop [--app PATH]     Open the desktop app
  starlings browser status|close-profile   Leftover browser profiles
  starlings clipboard image --out FILE     Save the clipboard's image
  starlings completion bash|zsh|fish|powershell
  starlings console                  A prompt for these commands";

/// Every subcommand of `starlings` with the words that may follow it, for
/// completion and for suggesting the nearest name.
pub const COMMANDS: &[(&str, &[&str])] = &[
    ("acp", &["--orchestrate"]),
    ("approvals", &["suggest", "test", "--apply"]),
    ("browser", &["status", "close-profile"]),
    ("checkpoints", &["list", "stats", "clear"]),
    ("clipboard", &["image"]),
    ("completion", &["bash", "zsh", "fish", "powershell"]),
    (
        "computer-use",
        &["install", "uninstall", "status", "doctor", "permissions"],
    ),
    (
        "config",
        &[
            "get",
            "set",
            "unset",
            "list",
            "show",
            "edit",
            "path",
            "env-path",
            "check",
            "migrate",
            "reference",
        ],
    ),
    ("console", &[]),
    ("debug", &["share", "delete"]),
    ("device", &["serve"]),
    ("desktop", &["--app", "--print"]),
    ("doctor", &["--call", "--fix", "--json"]),
    ("dump", &["--show-keys"]),
    ("flock", &["run"]),
    ("gateway", &["setup", "pair", "status", "run"]),
    (
        "import",
        &[
            "claude-code",
            "codex",
            "openclaw",
            "cursor",
            "--dry-run",
            "--secrets",
        ],
    ),
    ("insights", &["--days", "--source", "--json"]),
    (
        "jobs",
        &["add", "list", "remove", "pause", "resume", "run-now"],
    ),
    (
        "logs",
        &["-n", "-f", "--level", "--since", "--session", "--component"],
    ),
    ("lsp", &["list", "check"]),
    (
        "mcp",
        &[
            "add", "list", "get", "test", "remove", "login", "logout", "enable", "disable",
        ],
    ),
    (
        "migrate",
        &[
            "claude-code",
            "codex",
            "openclaw",
            "cursor",
            "--dry-run",
            "--secrets",
            "--sessions",
        ],
    ),
    ("model", &["--provider"]),
    ("models", &["--json"]),
    ("pause", &["--reason", "--status"]),
    ("pets", &["list", "use", "off"]),
    ("policy", &[]),
    (
        "profile",
        &[
            "list",
            "create",
            "use",
            "delete",
            "rename",
            "purge-identity",
            "migrate-identity",
        ],
    ),
    ("project", &["create", "ls", "rm", "use", "path"]),
    ("prompt-size", &["--json"]),
    ("resume", &["latest"]),
    ("secrets", &["onepassword", "bitwarden", "status"]),
    (
        "sessions",
        &[
            "list",
            "browse",
            "rename",
            "export",
            "import",
            "delete",
            "prune",
            "archive",
            "unarchive",
            "pin",
            "unpin",
            "pinned",
            "stats",
            "optimize",
            "repair",
            "recover",
            "set-journal-mode",
            "compress",
        ],
    ),
    ("security", &["audit"]),
    ("setup", &["--provider", "--model", "--non-interactive"]),
    (
        "skill",
        &[
            "install", "list", "show", "remove", "enable", "disable", "trust", "untrust", "export",
        ],
    ),
    ("skin", &["list", "use", "set"]),
    ("slack", &["manifest"]),
    ("status", &["--deep", "--full", "--json"]),
    ("tools", &["list", "enable", "disable", "--summary"]),
    ("unpause", &[]),
    ("uninstall", &["--purge", "--dry-run"]),
    (
        "update",
        &[
            "--check",
            "--channel",
            "--version",
            "--dry-run",
            "--backup",
            "--allow-downgrade",
        ],
    ),
    ("vault", &["init", "list", "set", "remove", "status"]),
    (
        "usage",
        &["--days", "--provider", "--model", "--account", "--json"],
    ),
    ("verify", &["--dry-run", "--timeout"]),
    ("worktree", &["list", "prune", "restore"]),
];

/// The options of a run, for completion and suggestions.
pub const OPTIONS: &[&str] = &[
    "-c",
    "--continue",
    "--conversation",
    "--resume",
    "--create-if-missing",
    "--in",
    "--no-restore-cwd",
    "--worktree",
    "--model",
    "--provider",
    "--base-url",
    "--api-key",
    "--reasoning",
    "--reasoning-effort",
    "--toolsets",
    "--skills",
    "--image",
    "--max-turns",
    "--run-budget",
    "--yolo",
    "--pass-session-id",
    "--source",
    "--usage-file",
    "--cpu-profile",
    "--ignore-user-config",
    "--ignore-rules",
    "--safe-mode",
    "--orchestrate",
    "--dry-run",
    "--output",
    "--no-project-instructions",
    "--plain",
    "--profile",
    "--help",
    "--version",
];

/// ` (did you mean '--x'?)` for an option that is not known, or nothing.
pub fn suggest_option(unknown: &str) -> String {
    let name = unknown.split('=').next().unwrap_or(unknown);
    match nearest(name, OPTIONS.iter().copied()) {
        Some(near) => format!(" (did you mean '{near}'?)"),
        None => String::new(),
    }
}

/// The subcommand a single mistyped word was probably meant to be.
pub fn suggest_command(word: &str) -> Option<&'static str> {
    if word.starts_with('-') || word.contains(char::is_whitespace) || word.len() < 3 {
        return None;
    }
    if COMMANDS.iter().any(|(name, _)| *name == word) {
        return None;
    }
    nearest(word, COMMANDS.iter().map(|(name, _)| *name))
}

/// Run the subcommand `argv` names, if it is one of this module's; `None`
/// leaves `argv` (possibly rewritten, for `resume`) to the caller.
pub async fn dispatch(argv: &mut Vec<String>) -> Option<i32> {
    let command = argv.get(1)?.clone();
    let rest: Vec<String> = argv[2..].to_vec();
    Some(match command.as_str() {
        "approvals" if rest.first().map(String::as_str) == Some("suggest") => {
            crate::approvals_suggest::run(&rest[1..]).await
        }
        "browser" => crate::computer_cmd::run_browser(&rest),
        "computer-use" => crate::computer_cmd::run_computer_use(&rest),
        "config" if rest.first().map(String::as_str) == Some("pull") => {
            crate::remote_config::pull_command(false).await
        }
        "config" if rest.first().map(String::as_str) == Some("trust-remote") => {
            crate::remote_config::pull_command(true).await
        }
        "config" => crate::config_cmd::run(&rest),
        "desktop" | "gui" => crate::computer_cmd::run_desktop(&rest),
        "sessions" => crate::sessions_cmd::run(&rest).await,
        "usage" => crate::usage_cmd::run_usage(&rest).await,
        "insights" => crate::usage_cmd::run_insights(&rest).await,
        "worktree" => crate::worktree_cmd::run(&rest),
        "completion" => completion(&rest),
        "console" => console(),
        "logs" => crate::report_cmd::logs(&rest),
        "dump" => crate::report_cmd::dump(&rest),
        "status" => crate::report_cmd::status(&rest).await,
        "prompt-size" => crate::report_cmd::prompt_size(&rest),
        "debug" => crate::report_cmd::debug(&rest).await,
        "project" => crate::workspace_cmd::project(&rest),
        "verify" => crate::workspace_cmd::verify(&rest),
        "clipboard" => crate::workspace_cmd::clipboard(&rest),
        "checkpoints" => crate::workspace_cmd::checkpoints(&rest).await,
        "tools" => crate::workspace_cmd::tools(&rest),
        "lsp" => crate::lsp_cmd::run(&rest).await,
        "migrate" => crate::import_cmd::migrate(&rest).await,
        "pets" => crate::look_cmd::run("pets", &rest),
        "secrets" => crate::integrations_cmd::run_secrets(&rest),
        "skin" => crate::look_cmd::run("skin", &rest),
        "slack" => crate::integrations_cmd::run_slack(&rest),
        // `starlings resume [NAME]` is `starlings --resume NAME`.
        "resume" => {
            let name = match rest.first() {
                Some(name) if !name.starts_with('-') => {
                    argv.remove(2);
                    name.clone()
                }
                _ => "latest".to_string(),
            };
            argv.splice(1..2, ["--resume".to_string(), name]);
            return None;
        }
        word if argv.len() == 2 => {
            let near = suggest_command(word)?;
            let suggest = Config::try_load().map_or(true, |config| config.display.suggest_commands);
            if !suggest {
                return None;
            }
            eprintln!(
                "starlings: '{word}' is not a command; did you mean '{near}'?\n  (to send it as a prompt: starlings -c {word})"
            );
            2
        }
        _ => return None,
    })
}

/// A path the user typed, as this system names it. Under WSL a Windows
/// path (`C:\\Users\\me\\app`) becomes its `/mnt/c/...` mount; `@NAME` is the
/// project NAME and `@` the project in use.
pub fn host_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(project) = text.strip_prefix('@') {
        if let Some(directory) = crate::workspace_cmd::project_path(project) {
            return directory;
        }
    }
    if is_wsl() {
        if let Some(converted) = windows_to_wsl(&text) {
            return converted;
        }
    }
    path.to_path_buf()
}

/// Whether this Linux is the Windows Subsystem for Linux.
pub fn is_wsl() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var_os("WSL_DISTRO_NAME").is_some()
            || std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft")))
}

/// `C:\\Users\\me` or `C:/Users/me` as `/mnt/c/Users/me`.
pub fn windows_to_wsl(path: &str) -> Option<PathBuf> {
    let bytes = path.as_bytes();
    let drive = (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
    .then(|| bytes[0].to_ascii_lowercase() as char)?;
    Some(PathBuf::from(format!(
        "/mnt/{drive}/{}",
        path[3..].replace('\\', "/")
    )))
}

/// What a run does once its conversation exists: record where a new one
/// was started, place the prefill messages, limit the offered tools to the
/// toolsets, remove disabled tools and tell the model its conversation ID.
pub async fn prepare_conversation(
    kernel: &AgentKernelImpl,
    config: &Config,
    thread: AgentId,
    new: bool,
    title: Option<&str>,
    instructions_enabled: bool,
) -> Result<(), String> {
    let here = std::env::current_dir().ok();
    if new {
        crate::sessions_cmd::record_start(
            kernel,
            thread,
            here.as_deref(),
            &config.run.source,
            title,
        );
        if let Some(path) = &config.run.prefill_messages_file {
            let messages = run_flags::prefill_messages(path)?;
            let conversation = kernel
                .agent_conversation_id(thread)
                .await
                .map_err(|error| error.to_string())?;
            kernel
                .context_manager
                .save_conversation(&conversation, thread, &messages)
                .map_err(|error| error.to_string())?;
        }
    }
    for tool in &config.run.disabled_tools {
        kernel.tool_registry.unregister(tool);
    }
    if !config.run.toolsets.is_empty() {
        let tools =
            run_flags::resolve_toolsets(config, &config.run.toolsets, &kernel.tool_registry)?;
        // The toolsets decide what is offered, so nothing is held back for
        // `tool_search`.
        kernel.tool_registry.set_offer_all_builtin_tools(true);
        kernel
            .set_agent_offered_tools(thread, Some(tools))
            .await
            .map_err(|error| error.to_string())?;
    }
    if config.run.pass_session_id {
        crate::session::load_project_instructions(
            kernel,
            instructions_enabled,
            here.as_deref(),
            &config.project_instructions,
            run_flags::prompt_notes(config, "cli", Some(thread)),
        )
        .await;
    }
    Ok(())
}

/// One headless turn under `[run] budget_seconds`: at the notice share of
/// the budget the model is told to wrap up; at the budget the turn is
/// stopped and the model is asked once for a summary, which is the result.
pub async fn run_budgeted_turn(
    hub: &ConversationHub,
    thread: AgentId,
    prompt: &str,
    mode: TurnMode,
    terminal: &mut Terminal<'_>,
    images: Vec<kernel::vision::ImageInput>,
    run: &RunSettings,
) -> Result<TurnReport, ConversationError> {
    if run.budget_seconds == 0 {
        return run_turn_images(hub, thread, prompt, mode, terminal, images).await;
    }
    let budget = Duration::from_secs(run.budget_seconds);
    let notice = budget.mul_f64(f64::from(run.budget_notice_percent.min(100)) / 100.0);
    let interrupt = std::sync::Arc::clone(&terminal.interrupt);
    let started = std::time::Instant::now();
    let stopped = {
        let turn = run_turn_images(hub, thread, prompt, mode, terminal, images);
        tokio::pin!(turn);
        let mut noticed = notice >= budget;
        loop {
            let deadline = if noticed { budget } else { notice };
            tokio::select! {
                report = &mut turn => return report,
                () = tokio::time::sleep(deadline.saturating_sub(started.elapsed())) => {
                    if noticed {
                        interrupt.notify_one();
                        break turn.await;
                    }
                    noticed = true;
                    if let Ok(Some(status)) = hub.turn_status(thread).await {
                        let _ = hub.steer_turn(thread, status.turn_id, run_flags::BUDGET_NOTICE).await;
                    }
                }
            }
        }
    }?;
    let _ = writeln!(
        terminal.progress,
        "\x1b[90m  The run budget of {} s is used up; asking for a summary.\x1b[0m",
        run.budget_seconds
    );
    let wrap_up = run_turn(
        hub,
        thread,
        run_flags::BUDGET_WRAP_UP,
        TurnMode::Direct,
        terminal,
    );
    match tokio::time::timeout(Duration::from_secs(120), wrap_up).await {
        Ok(Ok(report)) => Ok(report),
        _ => Ok(stopped),
    }
}

/// Write `--usage-file` and `--cpu-profile` for a finished headless run.
pub fn write_run_files(
    kernel: &AgentKernelImpl,
    config: &Config,
    thread: AgentId,
    report: &TurnReport,
    elapsed: Duration,
    profile: &Profile,
) {
    let stop_reason = serde_json::to_value(report.outcome.stop_reason)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default();
    let files = [
        config.run.usage_file.as_ref().map(|path| {
            (
                path,
                run_flags::usage_document(kernel, thread, &stop_reason, elapsed.as_secs_f64()),
            )
        }),
        config
            .run
            .profile_file
            .as_ref()
            .map(|path| (path, profile.document())),
    ];
    for (path, document) in files.into_iter().flatten() {
        if let Err(error) = run_flags::write_json(path, &document) {
            eprintln!("starlings: {error}");
        }
    }
}

/// Lines for the start of an interactive session: what session maintenance
/// did, a newer release, and the last messages of a resumed conversation.
pub async fn session_start_lines(
    kernel: &AgentKernelImpl,
    hub: &ConversationHub,
    config: &Config,
    thread: AgentId,
    recap: bool,
) -> Vec<String> {
    let mut lines = crate::sessions_cmd::maintain(kernel, hub, config, thread).await;
    lines.extend(crate::installation::update_notice(config));
    if recap && config.display.resume_history > 0 {
        for (role, text) in
            crate::commands::recent_history(kernel, thread, config.display.resume_history).await
        {
            let first: String = text
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(100)
                .collect();
            lines.push(format!(
                "  {} {first}",
                if role == "user" { "›" } else { " " }
            ));
        }
    }
    lines
}

/// The completion script of `shell`.
pub fn completion_script(shell: &str) -> Result<String, String> {
    let commands: Vec<&str> = COMMANDS.iter().map(|(name, _)| *name).collect();
    let options = OPTIONS.join(" ");
    match shell {
        "bash" => {
            let mut cases = String::new();
            for (name, words) in COMMANDS {
                cases.push_str(&format!(
                    "        {name}) words=\"{}\" ;;\n",
                    words.join(" ")
                ));
            }
            Ok(format!(
                "# starlings completion for bash: eval \"$(starlings completion bash)\"\n\
                 _starlings() {{\n    local cur words\n    cur=\"${{COMP_WORDS[COMP_CWORD]}}\"\n    \
                 if [ \"$COMP_CWORD\" -eq 1 ]; then\n        words=\"{} {options}\"\n    else\n        \
                 case \"${{COMP_WORDS[1]}}\" in\n{cases}        *) words=\"{options}\" ;;\n        esac\n    fi\n    \
                 COMPREPLY=($(compgen -W \"$words\" -- \"$cur\"))\n}}\n\
                 complete -o default -F _starlings starlings\n",
                commands.join(" ")
            ))
        }
        "zsh" => {
            let mut cases = String::new();
            for (name, words) in COMMANDS {
                cases.push_str(&format!(
                    "      {name}) compadd -- {} ;;\n",
                    words.join(" ")
                ));
            }
            Ok(format!(
                "#compdef starlings\n# starlings completion for zsh: eval \"$(starlings completion zsh)\"\n\
                 _starlings() {{\n  if (( CURRENT == 2 )); then\n    compadd -- {} {options}\n  else\n    \
                 case \"$words[2]\" in\n{cases}      *) compadd -- {options}; _files ;;\n    esac\n  fi\n}}\n\
                 compdef _starlings starlings\n",
                commands.join(" ")
            ))
        }
        "fish" => {
            let mut script = String::from(
                "# starlings completion for fish: starlings completion fish | source\n",
            );
            for (name, words) in COMMANDS {
                script.push_str(&format!(
                    "complete -c starlings -n __fish_use_subcommand -f -a {name}\n"
                ));
                if !words.is_empty() {
                    script.push_str(&format!(
                        "complete -c starlings -n '__fish_seen_subcommand_from {name}' -f -a '{}'\n",
                        words.join(" ")
                    ));
                }
            }
            for option in OPTIONS.iter().filter(|option| option.starts_with("--")) {
                script.push_str(&format!(
                    "complete -c starlings -n __fish_use_subcommand -l {}\n",
                    option.trim_start_matches('-')
                ));
            }
            Ok(script)
        }
        "powershell" | "pwsh" => {
            let mut table = String::new();
            for (name, words) in COMMANDS {
                table.push_str(&format!(
                    "    '{name}' = @({})\n",
                    words
                        .iter()
                        .map(|word| format!("'{word}'"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            Ok(format!(
                "# starlings completion for PowerShell: starlings completion powershell | Out-String | Invoke-Expression\n\
                 $script:StarlingsCommands = @{{\n{table}}}\n\
                 $script:StarlingsOptions = @({})\n\
                 Register-ArgumentCompleter -Native -CommandName starlings -ScriptBlock {{\n    \
                 param($wordToComplete, $commandAst, $cursorPosition)\n    \
                 $elements = @($commandAst.CommandElements | ForEach-Object {{ $_.ToString() }})\n    \
                 $command = if ($elements.Count -gt 1) {{ $elements[1] }} else {{ '' }}\n    \
                 $words = if ($elements.Count -le 2 -and -not $script:StarlingsCommands.ContainsKey($command)) {{\n        \
                 @($script:StarlingsCommands.Keys) + $script:StarlingsOptions\n    \
                 }} elseif ($script:StarlingsCommands.ContainsKey($command)) {{ $script:StarlingsCommands[$command] }} else {{ $script:StarlingsOptions }}\n    \
                 $words | Where-Object {{ $_ -like \"$wordToComplete*\" }} | Sort-Object | ForEach-Object {{\n        \
                 [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)\n    }}\n}}\n",
                OPTIONS
                    .iter()
                    .map(|option| format!("'{option}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
        other => Err(format!(
            "there is no completion for '{other}' (bash, zsh, fish, powershell)"
        )),
    }
}

fn completion(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some(shell) if !shell.starts_with('-') => match completion_script(shell) {
            Ok(script) => {
                print!("{script}");
                0
            }
            Err(error) => {
                eprintln!("starlings: {error}");
                2
            }
        },
        _ => {
            println!(
                "Usage: starlings completion bash|zsh|fish|powershell\n\n  \
                 bash:        eval \"$(starlings completion bash)\"\n  \
                 zsh:         eval \"$(starlings completion zsh)\"\n  \
                 fish:        starlings completion fish | source\n  \
                 PowerShell:  starlings completion powershell | Out-String | Invoke-Expression"
            );
            0
        }
    }
}

/// Split a console line into words; double quotes keep spaces.
pub fn console_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut any = false;
    for character in line.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            c => current.push(c),
        }
    }
    if any || !current.is_empty() {
        words.push(current);
    }
    words
}

/// `starlings console`: a prompt that runs this program's subcommands, and
/// nothing else, one per line.
fn console() -> i32 {
    let Ok(program) = std::env::current_exe() else {
        eprintln!("starlings: this program's path is not known");
        return 1;
    };
    eprintln!("Starlings console: a subcommand per line (help lists them, exit leaves).");
    let stdin = std::io::stdin();
    loop {
        eprint!("starlings> ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let words = console_words(&line);
        let Some(command) = words.first().map(String::as_str) else {
            continue;
        };
        match command {
            "exit" | "quit" => break,
            "help" | "?" => {
                eprintln!("{USAGE}");
                continue;
            }
            "console" => continue,
            _ => {}
        }
        if !COMMANDS.iter().any(|(name, _)| *name == command) {
            match suggest_command(command) {
                Some(near) => eprintln!("'{command}' is not a command; did you mean '{near}'?"),
                None => eprintln!("'{command}' is not a command; help lists them."),
            }
            continue;
        }
        if let Err(error) = std::process::Command::new(&program).args(&words).status() {
            eprintln!("starlings: {error}");
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistyped_command_or_option_gets_its_neighbour() {
        assert_eq!(suggest_command("sesions"), Some("sessions"));
        assert_eq!(
            suggest_command("statsu"),
            None,
            "two edits in a short word are a prompt"
        );
        assert_eq!(suggest_command("sessions"), None);
        assert_eq!(suggest_command("hello"), None);
        assert_eq!(suggest_option("--yollo"), " (did you mean '--yolo'?)");
        assert_eq!(suggest_option("--frobnicate"), "");
    }

    #[tokio::test]
    async fn resume_becomes_the_resume_option() {
        let mut argv: Vec<String> = ["starlings", "resume", "release notes", "--plain"]
            .iter()
            .map(|word| word.to_string())
            .collect();
        assert_eq!(dispatch(&mut argv).await, None);
        assert_eq!(argv, ["starlings", "--resume", "release notes", "--plain"]);
        let mut argv: Vec<String> = vec!["starlings".into(), "resume".into()];
        assert_eq!(dispatch(&mut argv).await, None);
        assert_eq!(argv, ["starlings", "--resume", "latest"]);
    }

    #[test]
    fn completion_scripts_name_every_command() {
        for shell in ["bash", "zsh", "fish", "powershell"] {
            let script = completion_script(shell).unwrap();
            for (name, _) in COMMANDS {
                assert!(script.contains(name), "{shell} lacks {name}");
            }
        }
        assert!(completion_script("tcsh").is_err());
    }

    #[test]
    fn windows_paths_map_to_their_wsl_mounts() {
        assert_eq!(
            windows_to_wsl(r"C:\Users\me\app"),
            Some(PathBuf::from("/mnt/c/Users/me/app"))
        );
        assert_eq!(
            windows_to_wsl("d:/work"),
            Some(PathBuf::from("/mnt/d/work"))
        );
        assert_eq!(windows_to_wsl("/home/me"), None);
        assert_eq!(windows_to_wsl("relative"), None);
    }

    #[test]
    fn console_lines_split_into_words() {
        assert_eq!(
            console_words("sessions rename abc \"New title\" "),
            ["sessions", "rename", "abc", "New title"]
        );
        assert!(console_words("   ").is_empty());
    }
}
