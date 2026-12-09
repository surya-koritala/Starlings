//! Reusable client plumbing for the command-line operator surfaces.
//!
//! `starlingsctl` intentionally owns no alternate kernel path: it connects and,
//! when configured, authenticates through the same [`starlings_sdk::KernelClient`]
//! used by the SDK and TUI.

use std::ops::{Deref, DerefMut};

use starlings_sdk::{ConnectionProfile, KernelClient, SdkError};

/// `starlings acp`: an Agent Client Protocol agent over stdio.
pub mod acp;
/// An external Agent Client Protocol agent used as a model (`acp-agent`).
pub mod acp_backend;
/// The HTTP API server: OpenAI-compatible routes, sessions and jobs.
pub mod api_server;
/// The chat backend shared by the desktop app and the web dashboard.
pub mod app;
/// `starlings approvals suggest`: always-allow rules from past approvals.
pub mod approvals_suggest;
/// `starlings login`, `logout` and `auth`: provider sign-in and stored keys.
pub mod auth;
/// `starlings board`: the task board of the `kanban_*` tools.
pub mod board_cmd;
/// `starlings browser`: attach to a running browser, saved logins.
pub mod browser_cmd;
/// The model catalog: context windows and list prices (`[model_catalog]`).
pub mod catalog;
/// The full-screen chat, the interactive client on a terminal.
pub mod chat;
/// `/backup export` and `/backup import` in a running chat.
pub mod chat_backup;
/// `starlingsctl cluster ...`: kernel-backed cluster administration.
pub mod cluster;
/// Slash commands shared by the chat and the line REPL.
pub mod commands;
/// `starlings computer-use`, `starlings desktop` and `starlings browser`.
pub mod computer_cmd;
/// `starlings config`: get, set, list, edit and check the configuration file.
pub mod config_cmd;
/// Every configuration key, read off the configuration structs.
pub mod config_schema;
/// Where provider keys entered in setup are kept.
pub mod credentials;
/// `starlings dashboard`: the web dashboard and its accounts.
pub mod dashboard_cmd;
/// `starlings device serve`: run a hosted agent's commands on this computer.
pub mod device_cmd;
/// `starlings doctor`: checks with a fix for each problem.
pub mod doctor;
/// `starlings doctor --fix` and `--ack`.
pub mod doctor_fix;
/// `starlings pause` / `resume`: the emergency stop.
pub mod estop_cmd;
/// Plugins, external memory, the persona and skill directories a run loads.
pub mod extensions;
/// `starlings fallback`: the `[[fallback]]` chain.
pub mod fallback_cmd;
/// First-run guidance when no model provider is configured.
pub mod first_run;
/// `starlings gateway` (chat platforms) and `starlings jobs` (scheduled jobs).
pub mod gateway_cmd;
/// `starlings gateway proxy`: an OpenAI-compatible endpoint over the
/// signed-in providers.
pub mod gateway_proxy;
/// `starlings hooks`: list, test and check the configured hooks.
pub mod hooks_cmd;
/// `starlings import`: skills, memory, instructions and MCP servers from other agents.
pub mod import_cmd;
/// `starlings update` and `starlings uninstall` through the built-in installer.
pub mod installation;
/// `starlings secrets` (set up `[secrets]`) and `starlings slack manifest`.
pub mod integrations_cmd;
/// `starlings journey` and `/journey`: what Starlings has learned over time.
pub mod journey;
/// The language of the terminal clients.
pub mod language;
/// `starlings local`: model files on this machine.
pub mod local_cmd;
/// `starlings skin` and `starlings pets`.
pub mod look_cmd;
/// `starlings lsp`: diagnostics from installed language servers.
pub mod lsp_cmd;
/// MCP servers from the operator's side: credentials, configuration edits
/// and the `mcpServers` import.
pub mod mcp;
/// `/mcp` and `/reload mcp` in the interactive session.
pub mod mcp_chat;
/// `/memory`: list, show, forget and pin memory entries.
pub mod memory_cmd;
/// `starlings memory setup|status|off|reset`: the external memory provider.
pub mod memory_provider_cmd;
/// Mixtures of agents: `/moa` and `starlings moa`.
pub mod moa;
/// `/model` in the interactive session.
pub mod model_switch;
/// Model and capability listing for the configured provider.
pub mod models;
/// Terminal front end for the orchestrator (`--orchestrate`).
pub mod orchestrate;
/// `starlings peer`: peer gateways and messages to them.
pub mod peer_cmd;
/// `/peripheral`: the trusted local operator surface for peripheral grants.
pub mod peripheral;
/// `SOUL.md` and named personalities (`/personality`).
pub mod persona;
/// `starlings plugin ...`: install, list, enable, update, search and remove plugins.
pub mod plugin_cmd;
/// Policy authoring reports for `starlings policy` and `starlingsctl policy-*`.
pub mod policy;
/// List prices of well-known models, for cost estimates.
pub mod pricing;
/// `starlings profile` and `--profile`: separate configurations and data.
pub mod profile_cmd;
/// `starlings profile rename|purge-identity|migrate-identity`.
pub mod profile_identity;
/// Provider registration shared by every first-party host surface.
///
/// Keeping this in the library prevents the server, interactive CLI, and
/// desktop shell from drifting on credential-source or endpoint behavior.
pub mod providers;
/// Rendering and answering `ask_user` questions in the interactive session.
pub mod questions;
/// `[config_backend]`: configuration fetched from a server (`starlings config pull`).
pub mod remote_config;
/// `starlings logs`, `dump`, `status`, `prompt-size` and `debug`.
pub mod report_cmd;
/// The interactive session's `/checkpoints`, `/rewind` and `/undo` commands.
pub mod rewind;
/// The per-run options of `starlings` (`-m`, `--continue`, `-t`, `--image`, ...).
pub mod run_flags;
/// `[secrets]`: keys from 1Password or Bitwarden.
pub mod secret_store;
/// `starlings security audit`: settings that weaken security, with fixes.
pub mod security_cmd;
/// `--open` / `--guarded` and the security mode line of `setup` and `doctor`.
pub mod security_mode;
/// `starlings serve`: run the HTTP API server.
pub mod serve_cmd;
/// Terminal front end of a conversation thread: the one runtime the
/// `starlings` binary drives.
pub mod session;
/// `starlings sessions` and the lookup behind `--continue` / `--resume`.
pub mod sessions_cmd;
/// `starlings setup` and `starlings model`.
pub mod setup;
/// `starlingsctl skill ...`: pack, sign, verify, install and manage skills.
pub mod skill_commands;
/// The skills hub: search, browse, install by name, update and audit.
pub mod skill_hub;
/// The rest of the slash commands, `!command`, and the work controls.
pub mod slash;
/// `starlings usage`: rate limits and account credit of the provider.
pub mod usage_cmd;
/// `starlings vault`: the encrypted vault.
pub mod vault_cmd;

/// Dispatch of the subcommands in this library; completion and console.
pub mod subcommands;
/// `/voice`: voice mode of the interactive chat.
pub mod voice_cmd;
/// `starlings project`, `verify`, `clipboard`, `checkpoints` and `tools`.
pub mod workspace_cmd;
/// `-w/--worktree` and `starlings worktree`.
pub mod worktree_cmd;

/// An authenticated (or deliberately unauthenticated) `starlingsctl` session.
///
/// Deref access keeps the binary's command handlers on the typed SDK without
/// copying that API into this crate. Tests use the same constructor, so command
/// line authentication cannot drift from the other public clients.
pub struct OperatorClient {
    inner: KernelClient,
}

impl OperatorClient {
    /// Connect to `addr` and optionally authenticate before returning.
    pub async fn connect(addr: &str, token: Option<&str>) -> Result<Self, SdkError> {
        Self::connect_profile(&ConnectionProfile::plaintext(addr), token).await
    }

    /// Connect through the shared secure first-party profile.
    pub async fn connect_profile(
        profile: &ConnectionProfile,
        token: Option<&str>,
    ) -> Result<Self, SdkError> {
        let inner = profile.connect(token).await?;
        Ok(Self { inner })
    }

    /// Rotate the authenticated credential without rebuilding the client.
    pub async fn rotate_auth(&mut self, token: impl Into<String>) -> Result<(), SdkError> {
        self.inner.authenticate(token).await
    }

    /// Close the owned SDK connection through its bounded graceful handshake.
    pub async fn close(self) -> Result<(), SdkError> {
        self.inner.close().await
    }
}

impl Deref for OperatorClient {
    type Target = KernelClient;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for OperatorClient {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

/// What the `starlings` terminal client can do, for the parity matrix
/// (`docs/PARITY.md`).
pub fn surface_capabilities() -> starlings_sdk::parity::SurfaceCapabilities {
    use starlings_sdk::parity::{Feature, Support, SurfaceCapabilities, UnbuiltReasons};
    SurfaceCapabilities::new(
        "starlings CLI",
        "starlings-cli",
        "the `starlings` binary: the full-screen chat on a terminal, the line REPL (`--plain` or no terminal), `-c`, pipe, `--conversation`, `--orchestrate`; covered by `crates/cli/tests/chat.rs` and `crates/cli/tests/orchestrate.rs`",
    )
    .with(Feature::Streaming, Support::Supported)
    .with(
        Feature::Interrupt,
        Support::Partial("Esc or Ctrl-C in the chat, Ctrl-C in the line REPL; a headless run is stopped by ending the process"),
    )
    .with(
        Feature::Steering,
        Support::Partial("in the chat, a line typed while a direct turn runs joins it (a turn that does not take it gets the line next); the line REPL reads input only between turns"),
    )
    .with(
        Feature::UserQuestions,
        Support::Partial("interactive clients only; a headless run declares that nobody can answer and the turn proceeds unanswered"),
    )
    .with(
        Feature::ToolApprovals,
        Support::Partial("interactive clients only (y once, s session rule, n deny); a headless run is never asked and the call is refused, as before"),
    )
    .with(Feature::PlanMode, Support::Supported)
    .with(Feature::SubagentVisibility, Support::Supported)
    .with(
        Feature::MemoryCommands,
        Support::Partial("`/memory` lists, shows, pins and forgets what the agent remembers in the interactive clients; editing and exporting is `starlingsctl memory`"),
    )
    .with(
        Feature::Receipts,
        Support::Partial("`/receipt [ID]` shows a turn's verified receipt with its sub-agents' and verifiers'; a headless run reports the receipt id with `--output json`; listing and offline verification are `starlingsctl receipt`"),
    )
    .with_unbuilt(UnbuiltReasons::NOT_CALLED_YET)
    .with(
        Feature::Rewind,
        Support::Partial("`/checkpoints`, `/rewind`, `/undo` and `/retry` in the interactive clients; there is no headless flag"),
    )
    .with(Feature::DryRun, Support::Supported)
    .with(
        Feature::Compaction,
        Support::Partial("automatic compaction on every turn and `/compress [focus]` (also `/compact`) in the interactive clients; there is no headless flag"),
    )
    .with(
        Feature::ComputerControlVisibility,
        Support::Partial("in a build with the `browser` feature and `[browser] enabled`, browser tool calls are shown as tool-call lines; the action class, snapshots and screenshots are not shown"),
    )
    .with(
        Feature::Skills,
        Support::Partial(starlings_sdk::parity::SKILLS_AS_TOOL_CALLS),
    )
    .with(
        Feature::SessionApprovalRules,
        Support::Partial("the chat's `s` installs the rule the server suggests and the REPL's `[s]ession rule` takes an editable prefix; listing and revoking rules is a wire operation neither exposes"),
    )
}

/// What the web dashboard (`starlings-server` with `STARLINGS_SERVER_WEB`)
/// can do, for the parity matrix (`docs/PARITY.md`).
pub fn web_surface_capabilities() -> starlings_sdk::parity::SurfaceCapabilities {
    starlings_sdk::parity::chat_window(starlings_sdk::parity::SurfaceCapabilities::new(
        "web",
        "starlings-cli",
        "the web dashboard `starlings-server` serves on loopback with a token (`STARLINGS_SERVER_WEB`): the desktop's Svelte UI on the same chat backend (`starlings_cli::app`); covered by `crates/cli/tests/app.rs` (HTTP and backend against a scripted model) and the Playwright smoke test `crates/tauri-app/ui/tests/web` against a scripted server",
    ))
}

/// What the ACP agent (`starlings acp`) can do, for the parity matrix
/// (`docs/PARITY.md`).
pub fn acp_surface_capabilities() -> starlings_sdk::parity::SurfaceCapabilities {
    use starlings_sdk::parity::{Feature, Support, SurfaceCapabilities, UnbuiltReasons};
    SurfaceCapabilities::new(
        "ACP",
        "starlings-cli",
        "`starlings acp`, an Agent Client Protocol agent on stdio; covered by `crates/cli/tests/acp.rs` in process and by `scripts/acp_client_check.py` against acpx, a published ACP client",
    )
    .with(Feature::Streaming, Support::Supported)
    .with(Feature::Interrupt, Support::Supported)
    .with(
        Feature::Steering,
        Support::Unsupported("ACP protocol version 1 has no way to add input to a running prompt"),
    )
    .with(
        Feature::UserQuestions,
        Support::Partial("a form (`elicitation/create`) where the client declares `elicitation.form`; any other client gets a permission card with the suggested answers and Skip, so a question without suggestions can only be skipped there"),
    )
    .with(Feature::ToolApprovals, Support::Supported)
    .with(
        Feature::PlanMode,
        Support::Partial("a plan can be allowed or rejected through a permission request; asking for changes cannot be expressed"),
    )
    .with(Feature::SubagentVisibility, Support::Supported)
    .with(
        Feature::MemoryCommands,
        Support::Partial("`/memory` as a prompt lists, shows, pins and forgets what the agent remembers; editing and exporting is `starlingsctl memory`"),
    )
    .with(Feature::Receipts, Support::Supported)
    .with_unbuilt(UnbuiltReasons::NOT_CALLED_YET)
    .with(
        Feature::SessionApprovalRules,
        Support::Partial("\"Allow for this session\" (`allow_always`) installs the rule the server suggests; the prefix cannot be edited and rules are not listed or revoked"),
    )
    .with(Feature::Rewind, Support::Supported)
    .with(Feature::DryRun, Support::Supported)
    .with(
        Feature::Compaction,
        Support::Partial("automatic compaction on every turn and `/compress [focus]` (also `/compact`) as a prompt"),
    )
    .with(
        Feature::ComputerControlVisibility,
        Support::Partial("in a build with the `browser` feature and `[browser] enabled`, browser tool calls are sent as tool calls of kind `other`; the action class, snapshots and screenshots are not sent"),
    )
    .with(
        Feature::Skills,
        Support::Partial("`/skills` lists the skills that apply to the session and `/skill enable|disable` switches one (announced with `available_commands_update`); the model loads enabled skills through the `skill` tools; installing is `starlingsctl skill`"),
    )
}

/// Serializes tests that change process environment variables.
#[cfg(test)]
pub(crate) mod test_env {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub fn lock() -> std::sync::MutexGuard<'static, ()> {
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
