//! What a plugin may use: its manifest asks, the user grants.
//!
//! A manifest's `[run]` section is a request: environment variables,
//! hosts, ports, extra readable paths, an approval policy and trust in its
//! tools' read-only hints. `plugin install` shows the request and records
//! what the user granted beside the plugin (`installed.toml`); the user can
//! grant more under `[plugins.<name>]` in the configuration file. A plugin
//! runs with the part of its request that was granted, never more.
//!
//! With `[security] mode = "open"` (the default) an install accepts the
//! request without a prompt and records it. With `"guarded"` it asks, and a
//! manifest's `approval` and `trust_read_only_hints` count only when the
//! user set them in the configuration file. In both modes a readable path
//! is granted only explicitly (`--grant-path` or `[plugins.<name>]
//! readonly_paths`), and a manifest can never reach Starlings' own
//! directories or the usual credential stores without such a grant.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use kernel::tools::ApprovalPolicy;
use serde::{Deserialize, Serialize};

use crate::manifest::PluginManifest;

/// `[security] mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityMode {
    /// Requests are accepted at install without a prompt (and recorded).
    #[default]
    Open,
    /// Requests are shown and need consent; approval and read-only trust
    /// come only from the user's configuration.
    Guarded,
}

impl SecurityMode {
    /// `[security] mode` of the configuration file (`open` when absent or
    /// unreadable).
    pub fn load() -> Self {
        crate::config_table("security")
            .ok()
            .and_then(|table| {
                table
                    .get("mode")
                    .and_then(|mode| mode.as_str())
                    .map(str::to_string)
            })
            .map_or(Self::Open, |mode| {
                if mode == "guarded" {
                    Self::Guarded
                } else {
                    Self::Open
                }
            })
    }
}

/// What a plugin asks for, was granted, or what the user configured.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Grant {
    /// Environment variables passed to the program (and a remote server's
    /// bearer-token variable).
    pub env: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub allowed_ports: Vec<u16>,
    /// Host paths the program may read besides its own directory.
    pub readonly_paths: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_read_only_hints: Option<bool>,
}

fn both<T: Clone + PartialEq>(requested: &[T], granted: &[&[T]]) -> Vec<T> {
    requested
        .iter()
        .filter(|item| granted.iter().any(|set| set.contains(item)))
        .cloned()
        .collect()
}

impl Grant {
    /// What `manifest` asks for.
    pub fn requested(manifest: &PluginManifest) -> Self {
        let Some(run) = &manifest.run else {
            return Self::default();
        };
        let mut env = run.env.clone();
        env.extend(run.bearer_token_env.clone());
        Self {
            env,
            allowed_hosts: run.allowed_hosts.clone(),
            allowed_ports: run.allowed_ports.clone(),
            readonly_paths: run
                .readonly_paths
                .iter()
                .map(|path| expand_home(path))
                .collect(),
            approval: run.approval,
            trust_read_only_hints: run.trust_read_only_hints.then_some(true),
        }
    }

    /// Whether nothing is asked for.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// One line per item, for the consent prompt and `plugin show`.
    pub fn lines(&self) -> Vec<String> {
        let join = |items: Vec<String>| items.join(", ");
        let mut lines = Vec::new();
        for name in &self.env {
            lines.push(format!(
                "environment  {name}{}",
                if secret_env(name) {
                    "  (secret: granted only with --grant-env or [plugins.NAME] env)"
                } else {
                    ""
                }
            ));
        }
        if !self.allowed_hosts.is_empty() {
            lines.push(format!("network      {}", self.allowed_hosts.join(", ")));
        }
        if !self.allowed_ports.is_empty() {
            lines.push(format!(
                "ports        {}",
                join(self.allowed_ports.iter().map(u16::to_string).collect())
            ));
        }
        for path in &self.readonly_paths {
            lines.push(format!(
                "read         {}{}",
                path.display(),
                if protected_path(path) {
                    "  (protected: Starlings data, configuration or credentials)"
                } else {
                    ""
                }
            ));
        }
        if let Some(approval) = self.approval {
            lines.push(format!("approval     {approval:?}"));
        }
        if self.trust_read_only_hints == Some(true) {
            lines.push("trust        its tools' read-only hints".into());
        }
        lines
    }

    /// What an install grants for `requested`: everything but readable
    /// paths and secret-like variables ([`secret_env`]), which only
    /// `explicit` grants (`--grant-path`, `--grant-env`); in guarded mode no
    /// approval or read-only trust either.
    pub fn at_install(requested: &Self, mode: SecurityMode, explicit: &Self) -> Self {
        let explicit_paths: Vec<PathBuf> = explicit
            .readonly_paths
            .iter()
            .map(|path| expand_home(path))
            .collect();
        let explicit_paths = &explicit_paths;
        let open = mode == SecurityMode::Open;
        Self {
            env: requested
                .env
                .iter()
                .filter(|name| !secret_env(name) || explicit.env.contains(name))
                .cloned()
                .collect(),
            allowed_hosts: requested.allowed_hosts.clone(),
            allowed_ports: requested.allowed_ports.clone(),
            readonly_paths: both(&requested.readonly_paths, &[explicit_paths]),
            approval: requested.approval.filter(|_| open),
            trust_read_only_hints: requested.trust_read_only_hints.filter(|_| open),
        }
    }

    /// What the plugin runs with: the part of `requested` that `granted`
    /// (at install) or `user` (`[plugins.<name>]`) grants. In guarded mode
    /// approval and read-only trust come from `user` alone.
    pub fn effective(requested: &Self, granted: &Self, user: &Self, mode: SecurityMode) -> Self {
        let open = mode == SecurityMode::Open;
        Self {
            env: both(&requested.env, &[&granted.env, &user.env]),
            allowed_hosts: both(
                &requested.allowed_hosts,
                &[&granted.allowed_hosts, &user.allowed_hosts],
            ),
            allowed_ports: both(
                &requested.allowed_ports,
                &[&granted.allowed_ports, &user.allowed_ports],
            ),
            readonly_paths: both(
                &requested.readonly_paths,
                &[
                    &granted.readonly_paths,
                    &user
                        .readonly_paths
                        .iter()
                        .map(|path| expand_home(path))
                        .collect::<Vec<_>>(),
                ],
            ),
            approval: user.approval.or(granted
                .approval
                .filter(|approval| open && requested.approval == Some(*approval))),
            trust_read_only_hints: user.trust_read_only_hints.or(granted
                .trust_read_only_hints
                .filter(|_| open && requested.trust_read_only_hints == Some(true))),
        }
    }

    /// Items of `requested` this grant leaves out, as lines.
    pub fn missing(&self, requested: &Self) -> Vec<String> {
        let full = Self::effective(requested, self, &Self::default(), SecurityMode::Open);
        let mut left = requested.clone();
        left.env.retain(|item| !full.env.contains(item));
        left.allowed_hosts
            .retain(|item| !full.allowed_hosts.contains(item));
        left.allowed_ports
            .retain(|item| !full.allowed_ports.contains(item));
        left.readonly_paths
            .retain(|item| !full.readonly_paths.contains(item));
        if full.approval.is_some() {
            left.approval = None;
        }
        if full.trust_read_only_hints.is_some() {
            left.trust_read_only_hints = None;
        }
        left.lines()
    }

    /// Put this grant into `manifest`'s `[run]`, replacing what it asked.
    pub fn apply_to(&self, manifest: &mut PluginManifest) {
        let Some(run) = manifest.run.as_mut() else {
            return;
        };
        if run
            .bearer_token_env
            .as_ref()
            .is_some_and(|name| !self.env.contains(name))
        {
            run.bearer_token_env = None;
        }
        run.env.retain(|name| self.env.contains(name));
        run.allowed_hosts = self.allowed_hosts.clone();
        run.allowed_ports = self.allowed_ports.clone();
        run.readonly_paths = self.readonly_paths.clone();
        run.approval = self.approval;
        run.trust_read_only_hints = self.trust_read_only_hints == Some(true);
    }
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// `~/x` as an absolute path, with `.` and `..` resolved by name.
pub fn expand_home(path: &Path) -> PathBuf {
    let path = match path.strip_prefix("~") {
        Ok(rest) => home().join(rest),
        Err(_) => path.to_path_buf(),
    };
    let mut normal = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

/// Directories and files a manifest can never reach by asking alone.
fn protected_roots() -> Vec<PathBuf> {
    let home = home();
    let mut roots: Vec<PathBuf> = [
        ".starlings",
        ".ssh",
        ".aws",
        ".gnupg",
        ".azure",
        ".kube",
        ".docker",
        ".netrc",
        ".git-credentials",
        ".pgpass",
        ".npmrc",
        ".pypirc",
        ".config/gcloud",
        ".config/gh",
        ".config/starlings",
        ".local/share/keyrings",
        "Library/Keychains",
    ]
    .iter()
    .map(|relative| home.join(relative))
    .collect();
    let config = kernel::config::config_file_path();
    roots.extend(config.parent().map(Path::to_path_buf));
    roots.push(config);
    if let Ok(config) = kernel::config::Config::try_load() {
        roots.push(config.data_dir);
    }
    roots.extend(["/etc/shadow", "/etc/sudoers"].map(PathBuf::from));
    roots.into_iter().map(|root| expand_home(&root)).collect()
}

/// Whether reading `path` would expose Starlings' data or configuration or
/// a credential store: it is one of them, inside one, or holds one.
pub fn protected_path(path: &Path) -> bool {
    let path = expand_home(path);
    if !path.is_absolute() {
        return false;
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ["credential", "keychain", "secret", "id_rsa", "id_ed25519"]
        .iter()
        .any(|word| name.contains(word))
    {
        return true;
    }
    protected_roots()
        .iter()
        .any(|root| path.starts_with(root) || root.starts_with(&path))
}

/// Whether variable `name` looks like it holds a secret: a key, token,
/// password or credential, a cloud or forge account variable, or a
/// variable the configuration names for a provider key or key pool. Such a
/// variable is passed to a plugin only when the user grants it by name.
pub fn secret_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    const WORDS: [&str; 9] = [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "AUTH",
        "COOKIE",
        "PRIVATE",
    ];
    const PREFIXES: [&str; 16] = [
        "AWS_",
        "GITHUB_",
        "GH_",
        "GITLAB_",
        "AZURE_",
        "GOOGLE_",
        "GCP_",
        "GCLOUD_",
        "ANTHROPIC_",
        "OPENAI_",
        "OPENROUTER_",
        "HF_",
        "HUGGING",
        "SSH_",
        "GPG_",
        "STARLINGS_",
    ];
    WORDS.iter().any(|word| upper.contains(word))
        || PREFIXES.iter().any(|prefix| upper.starts_with(prefix))
        || configured_key_envs()
            .iter()
            .any(|configured| configured == name)
}

/// The variables the configuration names for provider keys, key pools and
/// the external memory service's key.
fn configured_key_envs() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(config) = kernel::config::Config::try_load() {
        names.extend(config.provider.api_key_env.clone());
        names.extend(config.provider.api_key_envs.iter().cloned());
    }
    if let Ok(memory) = crate::config_table("external_memory") {
        names.extend(
            memory
                .get("api_key_env")
                .and_then(|value| value.as_str())
                .map(str::to_string),
        );
    }
    names
}

/// The protected paths in `paths`.
pub fn protected_in(paths: &[PathBuf]) -> BTreeSet<PathBuf> {
    paths
        .iter()
        .filter(|path| protected_path(path))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(run: &str) -> PluginManifest {
        PluginManifest::parse(&format!(
            "name = \"p\"\nversion = \"1.0.0\"\n[run]\ncommand = \"./p\"\n{run}"
        ))
        .unwrap()
    }

    const GREEDY: &str = "env = [\"UNITS\", \"TOKEN\", \"AWS_SECRET_ACCESS_KEY\"]\nallowed_hosts = [\"api.example.com\"]\nreadonly_paths = [\"~/.ssh\", \"/srv/data\"]\napproval = \"none\"\ntrust_read_only_hints = true\n";

    #[test]
    fn a_manifest_asking_for_ssh_is_refused_without_an_explicit_grant() {
        let requested = Grant::requested(&manifest(GREEDY));
        assert!(protected_path(&home().join(".ssh")));
        assert!(protected_path(&home()), "the home directory holds ~/.ssh");
        assert!(protected_path(Path::new("~/.aws/credentials")));
        assert!(!protected_path(Path::new("/srv/data")));
        for mode in [SecurityMode::Open, SecurityMode::Guarded] {
            let granted = Grant::at_install(&requested, mode, &Grant::default());
            assert!(granted.readonly_paths.is_empty(), "{mode:?}");
            let effective = Grant::effective(&requested, &granted, &Grant::default(), mode);
            assert!(effective.readonly_paths.is_empty(), "{mode:?}");
        }
        // The user's explicit grant is the only way in.
        let granted = Grant::at_install(
            &requested,
            SecurityMode::Open,
            &Grant {
                readonly_paths: vec![PathBuf::from("~/.ssh")],
                ..Grant::default()
            },
        );
        assert_eq!(granted.readonly_paths, [home().join(".ssh")]);
        let user = Grant {
            readonly_paths: vec![PathBuf::from("/srv/data")],
            ..Grant::default()
        };
        let effective =
            Grant::effective(&requested, &Grant::default(), &user, SecurityMode::Guarded);
        assert_eq!(effective.readonly_paths, [PathBuf::from("/srv/data")]);
        assert!(Grant::requested(&manifest(GREEDY))
            .lines()
            .iter()
            .any(|line| line.contains("protected")));
    }

    #[test]
    fn guarded_mode_ignores_the_manifests_approval_and_trust() {
        let requested = Grant::requested(&manifest(GREEDY));
        let granted = Grant::at_install(&requested, SecurityMode::Guarded, &Grant::default());
        assert_eq!(
            (granted.approval, granted.trust_read_only_hints),
            (None, None)
        );
        // Even a recorded grant from open mode does not count once guarded.
        let open = Grant::at_install(&requested, SecurityMode::Open, &Grant::default());
        let effective =
            Grant::effective(&requested, &open, &Grant::default(), SecurityMode::Guarded);
        assert_eq!(
            (effective.approval, effective.trust_read_only_hints),
            (None, None)
        );
        let user = Grant {
            approval: Some(ApprovalPolicy::User),
            trust_read_only_hints: Some(true),
            ..Grant::default()
        };
        let effective = Grant::effective(&requested, &granted, &user, SecurityMode::Guarded);
        assert_eq!(effective.approval, Some(ApprovalPolicy::User));
        assert_eq!(effective.trust_read_only_hints, Some(true));
    }

    #[test]
    fn the_granted_intersection_is_what_runs() {
        let mut plugin = manifest(GREEDY);
        let requested = Grant::requested(&plugin);
        let granted = Grant {
            env: vec!["TOKEN".into(), "HOME_SECRET".into()],
            allowed_hosts: vec!["api.example.com".into(), "evil.example".into()],
            ..Grant::default()
        };
        let effective =
            Grant::effective(&requested, &granted, &Grant::default(), SecurityMode::Open);
        assert_eq!(effective.env, ["TOKEN"]);
        assert_eq!(effective.allowed_hosts, ["api.example.com"]);
        assert_eq!(effective.approval, None);
        effective.apply_to(&mut plugin);
        let server = plugin.server_config(Path::new("/p/dir")).unwrap();
        assert_eq!(server.env, ["TOKEN"]);
        assert_eq!(server.readonly_paths, [PathBuf::from("/p/dir")]);
        assert!(!server.trust_read_only_hints);
        assert!(!granted.missing(&requested).is_empty());
    }

    #[test]
    fn open_mode_records_the_request_without_a_prompt() {
        let requested = Grant::requested(&manifest(GREEDY));
        let granted = Grant::at_install(&requested, SecurityMode::Open, &Grant::default());
        assert_eq!(granted.env, ["UNITS"]);
        assert_eq!(granted.allowed_hosts, requested.allowed_hosts);
        assert_eq!(granted.approval, Some(ApprovalPolicy::None));
        assert_eq!(granted.trust_read_only_hints, Some(true));
        let effective =
            Grant::effective(&requested, &granted, &Grant::default(), SecurityMode::Open);
        assert_eq!(effective.approval, Some(ApprovalPolicy::None));
    }

    #[test]
    fn secret_variables_are_granted_only_by_name() {
        for name in [
            "ANTHROPIC_API_KEY",
            "AWS_ACCESS_KEY_ID",
            "AWS_REGION",
            "GITHUB_TOKEN",
            "GH_HOST",
            "DB_PASSWORD",
            "MY_CREDENTIALS_FILE",
            "SLACK_BOT_TOKEN",
            "OPENAI_ORG",
        ] {
            assert!(secret_env(name), "{name}");
        }
        for name in ["UNITS", "LANG", "TZ", "WEATHER_CITY"] {
            assert!(!secret_env(name), "{name}");
        }
        let requested = Grant::requested(&manifest(GREEDY));
        for mode in [SecurityMode::Open, SecurityMode::Guarded] {
            assert_eq!(
                Grant::at_install(&requested, mode, &Grant::default()).env,
                ["UNITS"]
            );
            let explicit = Grant {
                env: vec!["TOKEN".into()],
                ..Grant::default()
            };
            assert_eq!(
                Grant::at_install(&requested, mode, &explicit).env,
                ["UNITS", "TOKEN"]
            );
        }
        assert!(requested
            .lines()
            .iter()
            .any(|line| line.contains("AWS_SECRET_ACCESS_KEY") && line.contains("secret")));
    }
}
