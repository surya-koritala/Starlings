//! Features built outside this module that slash commands front: voice,
//! plugins, the skills hub, scheduled jobs, the messaging gateway, mixture
//! of agents and the task board.
//!
//! Each is one [`Extension`]. A build that has the feature registers its
//! extension at start ([`register`]); until then the command says that the
//! feature is not in this build, and what there is instead.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use async_trait::async_trait;
use kernel::{AgentId, AgentKernelImpl};

/// A feature a slash command fronts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    /// `/voice`, `/wake`.
    Voice,
    /// `/plugins`, and the slash commands plugins add.
    Plugins,
    /// `/skills search|browse|inspect|audit`.
    SkillsHub,
    /// `/suggestions`, `/blueprint` (`/cron` runs `starlings jobs`).
    Cron,
    /// `/platforms pause|resume`, `/handoff`, `/restart`, `/sethome`,
    /// `/topic`, `/footer`, `/mute`, `/start`.
    Gateway,
    /// `/moa`.
    MixtureOfAgents,
    /// `/kanban`.
    Board,
    /// `/browser connect|disconnect`.
    Browser,
    /// `/fast`: a provider's faster service tier.
    ServiceTier,
}

impl Feature {
    pub fn label(self) -> &'static str {
        match self {
            Self::Voice => "voice",
            Self::Plugins => "plugins",
            Self::SkillsHub => "the skills hub",
            Self::Cron => "automation suggestions and blueprints",
            Self::Gateway => "this messaging-gateway control",
            Self::MixtureOfAgents => "mixture of agents",
            Self::Board => "the task board",
            Self::Browser => "attaching to a running browser",
            Self::ServiceTier => "a faster service tier",
        }
    }
}

/// What a command of an extension is run on.
pub struct Request<'a> {
    pub kernel: &'a Arc<AgentKernelImpl>,
    pub thread: AgentId,
    /// The command, with its slash (`/voice`).
    pub command: &'a str,
    /// The rest of the line.
    pub argument: &'a str,
}

/// What an extension answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reply {
    /// Lines to show.
    pub lines: Vec<String>,
    /// A prompt to run as the next turn.
    pub turn: Option<String>,
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            lines: text.into().lines().map(str::to_string).collect(),
            turn: None,
        }
    }
}

/// One feature's commands.
#[async_trait]
pub trait Extension: Send + Sync {
    /// Run `request`. `None` when this extension does not take the command.
    async fn run(&self, request: Request<'_>) -> Option<Reply>;

    /// Slash commands this extension adds (`/name`, what it does), for
    /// `/help` and completion.
    fn commands(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

type Registry = RwLock<HashMap<Feature, Arc<dyn Extension>>>;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

/// Plug `extension` in as `feature`, replacing an earlier one.
pub fn register(feature: Feature, extension: Arc<dyn Extension>) {
    registry()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(feature, extension);
}

/// The extension registered as `feature`.
pub fn get(feature: Feature) -> Option<Arc<dyn Extension>> {
    registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&feature)
        .cloned()
}

/// Every registered extension.
pub fn all() -> Vec<(Feature, Arc<dyn Extension>)> {
    registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .map(|(feature, extension)| (*feature, Arc::clone(extension)))
        .collect()
}

/// The line a command shows when its feature is not in this build; `instead`
/// names what there is.
pub fn unavailable(command: &str, feature: Feature, instead: &str) -> String {
    format!(
        "{command}: {} is not available in this build.{}{instead}",
        feature.label(),
        if instead.is_empty() { "" } else { " " }
    )
}

/// Run `command` through `feature`'s extension; without one (or when it
/// does not take the command) the "not available" line.
pub async fn run(feature: Feature, request: Request<'_>, instead: &str) -> Reply {
    let command = request.command.to_string();
    match get(feature) {
        Some(extension) => match extension.run(request).await {
            Some(reply) => reply,
            None => Reply::text(unavailable(&command, feature, instead)),
        },
        None => Reply::text(unavailable(&command, feature, instead)),
    }
}
