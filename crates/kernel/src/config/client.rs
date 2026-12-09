//! Settings of the first-party clients (`starlings`, its subcommands). The
//! kernel only carries them: none changes what the syscall gate admits.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

fn yes() -> bool {
    true
}

/// `[display]`: what the terminal clients show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DisplaySettings {
    /// `auto` (full-screen chat on a terminal), `chat` or `plain` (the line
    /// REPL, as `--plain`).
    pub interface: String,
    /// Messages of a resumed conversation shown again (0 shows none).
    pub resume_history: usize,
    /// End each turn of the line REPL with its tool and token counts.
    pub show_usage: bool,
    /// Add the conversation's cost so far to that line.
    pub show_cost: bool,
    /// Suggest the nearest command or option for one that is not known.
    pub suggest_commands: bool,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            interface: "auto".into(),
            resume_history: 12,
            show_usage: true,
            show_cost: false,
            suggest_commands: true,
        }
    }
}

/// `[sessions]`: saved conversations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionSettings {
    /// Give a new conversation a short title written by the auxiliary model
    /// (`[models] auxiliary`, else the conversation's model) after its first
    /// turn in an interactive session. Off keeps the first message as title.
    pub auto_title: bool,
    /// Delete conversations older than `retention_days` when an interactive
    /// session starts. Pinned conversations are kept.
    pub auto_prune: bool,
    /// Age in days after which `auto_prune` and `starlings sessions prune`
    /// (without `--older-than`) delete a conversation.
    pub retention_days: u32,
    /// Archive conversations untouched for this many days when an
    /// interactive session starts (0 never archives).
    pub auto_archive_days: u32,
    /// What `--continue` and `--resume latest` look at: `workspace` (the
    /// conversations of the current directory, else any) or `all`.
    pub scope: String,
    /// On resume, work in the directory the conversation was started in.
    pub restore_cwd: bool,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            auto_title: true,
            auto_prune: false,
            retention_days: 90,
            auto_archive_days: 0,
            scope: "workspace".into(),
            restore_cwd: true,
        }
    }
}

/// `[logging]`: the log file of the clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoggingSettings {
    /// `trace`, `debug`, `info`, `warn` or `error`; `RUST_LOG` wins.
    pub level: String,
    /// Also write log lines to `<data_dir>/logs/starlings.log`.
    pub file: bool,
    /// Size at which the log file is rotated.
    pub max_bytes: u64,
    /// Rotated files kept (`starlings.log.1` is the newest).
    pub max_files: u32,
}

impl Default for LoggingSettings {
    fn default() -> Self {
        Self {
            level: "info".into(),
            file: true,
            max_bytes: 10 * 1024 * 1024,
            max_files: 5,
        }
    }
}

/// `[network]`: how outgoing connections are made.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkSettings {
    /// Proxy for HTTP and HTTPS requests (`http://host:port`). The
    /// `HTTPS_PROXY` / `HTTP_PROXY` variables win when set.
    pub proxy: Option<String>,
    /// Hosts reached without the proxy (comma separated, as `NO_PROXY`).
    pub no_proxy: Option<String>,
    /// Connect to model providers over IPv4 only.
    pub force_ipv4: bool,
}

/// `[updates]`: `starlings update` and the update notice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdateSettings {
    /// Look for a newer release when an interactive session starts (at most
    /// once per `interval_hours`) and say so when there is one.
    pub check: bool,
    /// Hours between two looks.
    pub interval_hours: u32,
    /// Copy the configuration and the database before an update replaces
    /// the binaries.
    pub backup: bool,
    /// Let `starlings update --version` install an older release without
    /// `--allow-downgrade`.
    pub allow_downgrade: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            check: true,
            interval_hours: 24,
            backup: true,
            allow_downgrade: true,
        }
    }
}

/// `[run]`: defaults of the per-run options of `starlings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunSettings {
    /// Toolsets offered to the agent (`-t/--toolsets`); empty offers every
    /// tool.
    pub toolsets: Vec<String>,
    /// Tools taken out of the registry at start (`starlings tools disable`):
    /// a call to one fails as an unknown tool.
    pub disabled_tools: Vec<String>,
    /// Skills loaded into every new conversation (`-s/--skills`).
    pub skills: Vec<String>,
    /// Wall-clock budget of a headless run in seconds (`--run-budget`); 0
    /// is no budget.
    pub budget_seconds: u64,
    /// Share of the budget after which the model is told to wrap up.
    pub budget_notice_percent: u8,
    /// Start every session in a git worktree of its own (`-w/--worktree`).
    pub worktree: bool,
    /// Tell the model its conversation ID (`--pass-session-id`).
    pub pass_session_id: bool,
    /// Where a conversation comes from, recorded with it (`--source`).
    pub source: String,
    /// Run with `[approvals] mode = "off"`: approval requests are answered
    /// with yes (`--yolo`, the same as `--approvals off`).
    pub yolo: bool,
    /// File a headless run writes its usage and cost to (`--usage-file`).
    pub usage_file: Option<PathBuf>,
    /// File the run writes a timing profile to (`--cpu-profile`).
    pub profile_file: Option<PathBuf>,
    /// Messages placed at the start of every new conversation: a JSON array
    /// of `{"role": "user"|"assistant", "content": "..."}`.
    pub prefill_messages_file: Option<PathBuf>,
    /// Start with nothing extra (`--safe-mode`): no plugins, external
    /// memory, persona or skill directories, besides what `--ignore-user-config`
    /// and `--ignore-rules` leave out.
    pub safe_mode: bool,
    /// The desktop app `starlings desktop` opens; unset looks where the
    /// installers put it.
    pub desktop_app: Option<PathBuf>,
}

impl Default for RunSettings {
    fn default() -> Self {
        Self {
            toolsets: Vec::new(),
            disabled_tools: Vec::new(),
            skills: Vec::new(),
            budget_seconds: 0,
            budget_notice_percent: 80,
            worktree: false,
            pass_session_id: false,
            source: "cli".into(),
            yolo: false,
            usage_file: None,
            profile_file: None,
            prefill_messages_file: None,
            safe_mode: false,
            desktop_app: None,
        }
    }
}

/// `[debug]`: `starlings debug`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DebugSettings {
    /// Where `starlings debug share` uploads its redacted report (an HTTP
    /// endpoint that answers a POST with the report's URL). Unset keeps the
    /// report in a local file.
    pub share_url: Option<String>,
}

/// One language server of `[lsp.servers.<name>]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LspServerSettings {
    /// The program to start.
    pub command: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// File extensions it handles, without the dot.
    pub extensions: Vec<String>,
    /// The LSP language id sent with a file; the first extension when unset.
    pub language_id: Option<String>,
}

/// `[lsp]`: language servers for `starlings lsp`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LspSettings {
    /// Use language servers. A server that is not installed is skipped.
    pub enabled: bool,
    /// Seconds to wait for a server's diagnostics of one file.
    pub timeout_secs: u64,
    /// Servers besides the built-in ones, or replacements for them by name.
    pub servers: BTreeMap<String, LspServerSettings>,
}

impl Default for LspSettings {
    fn default() -> Self {
        Self {
            enabled: yes(),
            timeout_secs: 20,
            servers: BTreeMap::new(),
        }
    }
}
