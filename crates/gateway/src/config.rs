//! `gateway.toml`: which chat platforms the gateway connects and who may
//! talk to it. It lives beside the configuration file, so each profile has
//! its own. Bot tokens and passwords are never in it: `starlings gateway
//! setup` keeps them in the credential store.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The platforms, in the order they are set up and started.
pub const PLATFORMS: [&str; 4] = ["telegram", "discord", "slack", "email"];

/// `gateway.toml` beside the configuration file.
pub fn path() -> PathBuf {
    kernel::config::config_file_path().with_file_name("gateway.toml")
}

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    /// How often a streaming reply is edited, in milliseconds.
    #[serde(default = "default_edit_interval")]
    pub edit_interval_ms: u64,
    /// Permission profile of the agents behind chats; the configuration's
    /// `permission_profile` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram: Option<ChatPlatform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discord: Option<ChatPlatform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slack: Option<ChatPlatform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<EmailPlatform>,
}

fn default_edit_interval() -> u64 {
    1000
}

/// Telegram, Discord or Slack.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatPlatform {
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// User ids that may talk to the agent besides the paired owner. Only
    /// the owner answers approvals and questions, unless `approvers` names
    /// more.
    #[serde(default)]
    pub allowed_users: Vec<String>,
    /// User ids that may answer approval requests besides the owner (not
    /// questions). Each must also be the owner or in `allowed_users`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvers: Vec<String>,
    /// Another API address (a proxy, or a test server).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
}

/// Email: IMAP for incoming mail, SMTP for replies.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailPlatform {
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// The address replies come from.
    pub address: String,
    /// Login name (the address when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    pub imap_host: String,
    #[serde(default = "imap_port")]
    pub imap_port: u16,
    pub smtp_host: String,
    #[serde(default = "smtp_port")]
    pub smtp_port: u16,
    /// `tls` (implicit TLS) or `starttls` for SMTP; `plain` is accepted for
    /// a loopback server only.
    #[serde(default = "tls")]
    pub smtp_security: String,
    /// `tls`, or `plain` for a loopback server only.
    #[serde(default = "tls")]
    pub imap_security: String,
    #[serde(default = "poll_seconds")]
    pub poll_seconds: u64,
    /// Senders that may talk to the agent besides the paired owner.
    #[serde(default)]
    pub allowed_users: Vec<String>,
    /// Senders that may answer approval requests besides the owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvers: Vec<String>,
    /// The authserv-id your receiving mail server writes in
    /// `Authentication-Results` (for example `mx.google.com`). Only that
    /// server's result counts; with none, no mail is accepted.
    #[serde(default)]
    pub authserv_id: String,
    /// Accept only mail that server authenticated for its From domain
    /// (DMARC pass, or DKIM pass aligned with it).
    #[serde(default = "enabled")]
    pub require_authenticated: bool,
}

fn enabled() -> bool {
    true
}
fn imap_port() -> u16 {
    993
}
fn smtp_port() -> u16 {
    465
}
fn tls() -> String {
    "tls".into()
}
fn poll_seconds() -> u64 {
    30
}

impl EmailPlatform {
    /// An email platform with the default ports, security and polling.
    pub fn with_defaults() -> Self {
        Self {
            enabled: true,
            imap_port: imap_port(),
            smtp_port: smtp_port(),
            smtp_security: tls(),
            imap_security: tls(),
            poll_seconds: poll_seconds(),
            require_authenticated: true,
            ..Self::default()
        }
    }
}

impl GatewayConfig {
    /// Read `path`; a missing file is an empty configuration.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                edit_interval_ms: default_edit_interval(),
                ..Self::default()
            }),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    /// Write `path`, readable by its owner only.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let text = toml::to_string_pretty(self).map_err(|error| error.to_string())?;
        kernel::config::write_owner_only_atomic(path, text.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The users besides the owner that `platform` lets talk.
    pub fn allowed_users(&self, platform: &str) -> &[String] {
        match platform {
            "telegram" => self.telegram.as_ref().map(|p| p.allowed_users.as_slice()),
            "discord" => self.discord.as_ref().map(|p| p.allowed_users.as_slice()),
            "slack" => self.slack.as_ref().map(|p| p.allowed_users.as_slice()),
            "email" => self.email.as_ref().map(|p| p.allowed_users.as_slice()),
            _ => None,
        }
        .unwrap_or(&[])
    }

    /// The users besides the owner that `platform` lets answer approvals:
    /// its `approvers` that may also talk to it.
    pub fn approvers(&self, platform: &str) -> Vec<String> {
        let approvers = match platform {
            "telegram" => self.telegram.as_ref().map(|p| p.approvers.as_slice()),
            "discord" => self.discord.as_ref().map(|p| p.approvers.as_slice()),
            "slack" => self.slack.as_ref().map(|p| p.approvers.as_slice()),
            "email" => self.email.as_ref().map(|p| p.approvers.as_slice()),
            _ => None,
        }
        .unwrap_or(&[]);
        let allowed = self.allowed_users(platform);
        approvers
            .iter()
            .filter(|user| allowed.contains(user))
            .cloned()
            .collect()
    }

    /// The platforms configured and enabled.
    pub fn enabled(&self) -> Vec<&'static str> {
        PLATFORMS
            .into_iter()
            .filter(|platform| match *platform {
                "telegram" => self.telegram.as_ref().is_some_and(|p| p.enabled),
                "discord" => self.discord.as_ref().is_some_and(|p| p.enabled),
                "slack" => self.slack.as_ref().is_some_and(|p| p.enabled),
                _ => self.email.as_ref().is_some_and(|p| p.enabled),
            })
            .collect()
    }
}

/// Credential-store names of a platform's secrets.
pub fn secret_names(platform: &str) -> &'static [&'static str] {
    match platform {
        "telegram" => &["gateway.telegram"],
        "discord" => &["gateway.discord"],
        // The bot token posts; the app-level token opens Socket Mode.
        "slack" => &["gateway.slack", "gateway.slack.app"],
        "email" => &["gateway.email"],
        _ => &[],
    }
}
