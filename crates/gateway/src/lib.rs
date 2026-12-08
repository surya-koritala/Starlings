//! `starlings gateway`: chat platforms as clients of the conversation hub,
//! and the scheduler of scheduled jobs.
//!
//! The gateway is a user-space host like the CLI: it installs the
//! conversation hub in process and drives threads through it, so every
//! tool call of a chat goes through the syscall gate, and approvals and
//! questions are server requests answered only by the paired owner (see
//! [`Gateway`]). Platforms implement [`platform::Platform`].

pub mod config;
pub mod discord;
pub mod email;
mod gateway;
pub mod jobs;
pub mod net;
pub mod platform;
pub mod slack;
pub mod state;
pub mod telegram;

use std::sync::Arc;

pub use gateway::{Gateway, HELP};

/// The secrets of the configured platforms, by credential-store name
/// ([`config::secret_names`]).
pub type Secrets = std::collections::BTreeMap<String, String>;

/// The platforms `config` enables, built with their `secrets`; a platform
/// whose secret is missing is reported and left out.
pub fn platforms(
    config: &config::GatewayConfig,
    secrets: &Secrets,
) -> (Vec<Arc<dyn platform::Platform>>, Vec<String>) {
    let mut built: Vec<Arc<dyn platform::Platform>> = Vec::new();
    let mut problems = Vec::new();
    for name in config.enabled() {
        let secret = |key: &str| secrets.get(key).filter(|value| !value.is_empty()).cloned();
        let names = config::secret_names(name);
        let missing = || format!("{name}: no stored token; run `starlings gateway setup {name}`");
        match name {
            "telegram" => match secret(names[0]) {
                Some(token) => built.push(Arc::new(telegram::Telegram::new(
                    token,
                    config.telegram.as_ref().and_then(|p| p.api_base.clone()),
                ))),
                None => problems.push(missing()),
            },
            "discord" => match secret(names[0]) {
                Some(token) => built.push(Arc::new(discord::Discord::new(
                    token,
                    config.discord.as_ref().and_then(|p| p.api_base.clone()),
                ))),
                None => problems.push(missing()),
            },
            "slack" => match (secret(names[0]), secret(names[1])) {
                (Some(bot), Some(app)) => built.push(Arc::new(slack::Slack::new(
                    bot,
                    app,
                    config.slack.as_ref().and_then(|p| p.api_base.clone()),
                ))),
                _ => problems.push(missing()),
            },
            _ => match (config.email.clone(), secret(names[0])) {
                (Some(email), Some(password)) => {
                    built.push(Arc::new(email::Email::new(email, password)))
                }
                _ => problems.push(missing()),
            },
        }
    }
    (built, problems)
}

/// What the gateway can do, for the parity matrix (`docs/PARITY.md`).
pub fn surface_capabilities() -> starlings_sdk::parity::SurfaceCapabilities {
    use starlings_sdk::parity::{Feature, Support, SurfaceCapabilities, UnbuiltReasons};
    SurfaceCapabilities::new(
        "gateway",
        "starlings-gateway",
        "`starlings gateway`: Telegram, Discord, Slack and email chats as threads; covered by `crates/gateway/tests/platforms.rs` against local mocks of each platform's API",
    )
    .with(
        Feature::Streaming,
        Support::Partial("Telegram, Discord and Slack show the answer as edits of one message; email sends it when it is complete"),
    )
    .with(Feature::Interrupt, Support::Partial("`/stop` in the chat"))
    .with(
        Feature::Steering,
        Support::Partial("a message sent while a direct turn runs joins it; one the turn cannot take is answered with a note"),
    )
    .with(
        Feature::UserQuestions,
        Support::Partial("answered by the paired owner with a choice button or a typed reply"),
    )
    .with(
        Feature::ToolApprovals,
        Support::Partial("Approve and Deny buttons, or a typed approve or deny (with a one-time token by email); only the paired owner's answer is accepted"),
    )
    .with(
        Feature::PlanMode,
        Support::Unsupported("chat turns are direct; plans are approved in the interactive clients"),
    )
    .with(
        Feature::SubagentVisibility,
        Support::Unsupported("only the agent's own tool calls are shown, as a status while no text has arrived"),
    )
    .with(
        Feature::MemoryCommands,
        Support::Unsupported("there are no memory commands in a chat; use `starlings` or `starlingsctl memory`"),
    )
    .with(
        Feature::Receipts,
        Support::Unsupported("receipts are written for every turn but not shown in a chat; read them with `starlingsctl receipt`"),
    )
    .with_unbuilt(UnbuiltReasons::NOT_CALLED_YET)
    .with(
        Feature::SessionApprovalRules,
        Support::Unsupported("a chat approves one call at a time; session rules are offered in the interactive clients"),
    )
    .with(
        Feature::Compaction,
        Support::Partial("automatic compaction applies to its turns; there is no command for it in a chat"),
    )
    .with(
        Feature::ComputerControlVisibility,
        Support::Unsupported("browser and desktop calls appear only as a status line"),
    )
    .with(
        Feature::Skills,
        Support::Partial(starlings_sdk::parity::SKILLS_AS_TOOL_CALLS),
    )
}
