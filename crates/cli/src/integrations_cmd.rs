//! `starlings secrets onepassword|bitwarden|status` (setting up `[secrets]`)
//! and `starlings slack manifest` (the Slack app the gateway needs).

use std::path::Path;
use std::process::{Command, Stdio};

use kernel::config::{config_file_path, Config};
use serde_json::{json, Value};

use crate::secret_store;

const SECRETS_USAGE: &str = "\
Usage:
  starlings secrets onepassword|bitwarden [--provider-key REF] [--env NAME=REF]... [--no-test]
                     Check that `op` / `bw` is installed and signed in, test-read each
                     reference (the value is never shown) and write it to [secrets]
  starlings secrets status            Each reference in [secrets] and whether it reads

References: op://VAULT/ITEM/FIELD (1Password) or bw://ITEM[/FIELD] (Bitwarden).";

const SLACK_USAGE: &str = "\
Usage:
  starlings slack manifest [--name NAME] [-o FILE]
                     The Slack app manifest the gateway needs (Socket Mode, the bot
                     scopes and message events). Paste it at api.slack.com/apps ->
                     Create New App -> From a manifest, then run
                     `starlings gateway setup slack` with the two tokens.";

/// The password manager behind a `[secrets]` reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vault {
    OnePassword,
    Bitwarden,
}

impl Vault {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "onepassword" | "1password" | "op" => Some(Self::OnePassword),
            "bitwarden" | "bw" => Some(Self::Bitwarden),
            _ => None,
        }
    }

    /// The command-line program that reads its secrets.
    pub fn program(self) -> &'static str {
        match self {
            Self::OnePassword => "op",
            Self::Bitwarden => "bw",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::OnePassword => "op://",
            Self::Bitwarden => "bw://",
        }
    }

    fn sign_in_hint(self) -> &'static str {
        match self {
            Self::OnePassword => {
                "install the 1Password CLI (https://developer.1password.com/docs/cli), then `op signin` (or set OP_SERVICE_ACCOUNT_TOKEN)"
            }
            Self::Bitwarden => {
                "install the Bitwarden CLI (https://bitwarden.com/help/cli/), then `bw login` and `export BW_SESSION=$(bw unlock --raw)`"
            }
        }
    }
}

/// Whether `program` (the vault's CLI or a stand-in) is installed and
/// signed in; `Ok` carries what it says about the account.
pub fn signed_in(vault: Vault, program: &str) -> Result<String, String> {
    let arguments: &[&str] = match vault {
        Vault::OnePassword => &["whoami", "--format", "json"],
        Vault::Bitwarden => &["status"],
    };
    let output = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run {program} ({error}): {}", vault.sign_in_hint()))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let status: Value = serde_json::from_str(text.trim()).unwrap_or(Value::Null);
    match vault {
        Vault::OnePassword if output.status.success() => Ok(status["email"]
            .as_str()
            .or(status["url"].as_str())
            .unwrap_or("signed in")
            .to_string()),
        Vault::Bitwarden if output.status.success() && status["status"] == "unlocked" => Ok(status
            ["userEmail"]
            .as_str()
            .unwrap_or("unlocked")
            .to_string()),
        Vault::Bitwarden if output.status.success() => Err(format!(
            "the vault is {}: {}",
            status["status"].as_str().unwrap_or("not unlocked"),
            vault.sign_in_hint()
        )),
        _ => Err(format!(
            "{program} is not signed in: {}",
            vault.sign_in_hint()
        )),
    }
}

/// What `starlings secrets VAULT ARGS` writes: `(key, reference)` pairs of
/// `[secrets]`, each checked to belong to `vault`.
pub fn references(vault: Vault, args: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut found = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let value = args.get(index + 1).cloned();
        match (args[index].as_str(), value) {
            ("--provider-key", Some(reference)) => {
                found.push(("secrets.provider_key".to_string(), reference))
            }
            ("--env", Some(pair)) => {
                let (name, reference) =
                    pair.split_once('=')
                        .filter(|(name, _)| !name.is_empty())
                        .ok_or_else(|| format!("--env takes NAME=REF, not '{pair}'"))?;
                found.push((format!("secrets.env.{name}"), reference.to_string()));
            }
            ("--no-test", _) => {
                index += 1;
                continue;
            }
            (other, _) => return Err(format!("unexpected '{other}'\n\n{SECRETS_USAGE}")),
        }
        index += 2;
    }
    for (_, reference) in &found {
        if !reference.starts_with(vault.prefix()) {
            return Err(format!(
                "'{reference}' is not a {} reference ({}...)",
                vault.program(),
                vault.prefix()
            ));
        }
        secret_store::command_for(reference)?;
    }
    Ok(found)
}

/// Set up `[secrets]` in the configuration file at `path`: check the
/// vault, read each reference with `read` (unless `test` is off) and write
/// them. Values are never printed or stored.
pub fn setup(
    path: &Path,
    vault: Vault,
    program: &str,
    args: &[String],
    read: &dyn Fn(&str) -> Result<String, String>,
) -> Result<Vec<String>, String> {
    let account = signed_in(vault, program)?;
    let mut lines = vec![format!("{}: {account}", vault.program())];
    let found = references(vault, args)?;
    let test = !args.iter().any(|argument| argument == "--no-test");
    for (key, reference) in &found {
        if test {
            let secret = read(reference).map_err(|error| format!("{reference}: {error}"))?;
            lines.push(format!(
                "  {reference}: read ({} characters)",
                secret.chars().count()
            ));
        }
        crate::config_cmd::set(path, key, &format!("\"{}\"", reference.escape_default()))?;
        lines.push(format!("  {key} = \"{reference}\""));
    }
    if found.is_empty() {
        lines.push(format!(
            "Nothing written. Name references: --provider-key {}... or --env NAME={}...",
            vault.prefix(),
            vault.prefix()
        ));
    } else {
        lines.push(format!("Written to {}.", path.display()));
    }
    Ok(lines)
}

/// `starlings secrets status`: every reference and whether it reads.
pub fn status(config: &Config, read: &dyn Fn(&str) -> Result<String, String>) -> Vec<String> {
    let mut entries: Vec<(String, String)> = config
        .secrets
        .provider_key
        .iter()
        .map(|reference| ("provider_key".to_string(), reference.clone()))
        .collect();
    entries.extend(
        config
            .secrets
            .env
            .iter()
            .map(|(name, reference)| (format!("env.{name}"), reference.clone())),
    );
    if entries.is_empty() {
        return vec![
            "[secrets] names no references (starlings secrets onepassword|bitwarden sets them up)."
                .into(),
        ];
    }
    entries
        .into_iter()
        .map(|(key, reference)| match read(&reference) {
            Ok(_) => format!("  {key:<24} {reference}  reads"),
            Err(error) => format!("  {key:<24} {reference}  does not read: {error}"),
        })
        .collect()
}

/// The Slack app manifest for the gateway's Socket Mode connection.
pub fn slack_manifest(name: &str) -> Value {
    json!({
        "display_information": {
            "name": name,
            "description": "Talk to your Starlings agent from Slack",
        },
        "features": {
            "app_home": {
                "home_tab_enabled": false,
                "messages_tab_enabled": true,
                "messages_tab_read_only_enabled": false,
            },
            "bot_user": {"display_name": name, "always_online": true},
        },
        "oauth_config": {
            "scopes": {
                "bot": [
                    "chat:write",
                    "channels:history",
                    "groups:history",
                    "im:history",
                    "mpim:history",
                    "files:read",
                ],
            },
        },
        "settings": {
            "event_subscriptions": {
                "bot_events": [
                    "message.channels",
                    "message.groups",
                    "message.im",
                    "message.mpim",
                ],
            },
            "interactivity": {"is_enabled": true},
            "org_deploy_enabled": false,
            "socket_mode_enabled": true,
            "token_rotation_enabled": false,
        },
    })
}

fn value_of<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|argument| argument == name)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
}

fn finish(command: &str, result: Result<Vec<String>, String>) -> i32 {
    match result {
        Ok(lines) => {
            lines.iter().for_each(|line| println!("{line}"));
            0
        }
        Err(error) => {
            eprintln!("starlings {command}: {error}");
            1
        }
    }
}

/// Run `starlings secrets ARGS`.
pub fn run_secrets(args: &[String]) -> i32 {
    let path = config_file_path();
    match args.first().map(String::as_str) {
        Some("status") => finish(
            "secrets",
            Config::try_load_from(&path)
                .map(|config| status(&config, &secret_store::read))
                .map_err(|error| error.to_string()),
        ),
        Some(name) if Vault::parse(name).is_some() => {
            let vault = Vault::parse(name).unwrap_or(Vault::OnePassword);
            finish(
                "secrets",
                setup(
                    &path,
                    vault,
                    vault.program(),
                    &args[1..],
                    &secret_store::read,
                ),
            )
        }
        Some("-h" | "--help" | "help") | None => {
            println!("{SECRETS_USAGE}");
            0
        }
        Some(other) => {
            eprintln!("starlings secrets: unknown '{other}'\n\n{SECRETS_USAGE}");
            2
        }
    }
}

/// Run `starlings slack ARGS`.
pub fn run_slack(args: &[String]) -> i32 {
    if args.first().map(String::as_str) != Some("manifest") {
        println!("{SLACK_USAGE}");
        return i32::from(!matches!(
            args.first().map(String::as_str),
            Some("-h" | "--help" | "help") | None
        ));
    }
    let name = value_of(args, "--name").unwrap_or("Starlings");
    let text = serde_json::to_string_pretty(&slack_manifest(name)).unwrap_or_default();
    match value_of(args, "-o") {
        Some(file) => finish(
            "slack",
            std::fs::write(file, text + "\n")
                .map(|()| vec![format!("Wrote the manifest to {file}")])
                .map_err(|error| format!("{file}: {error}")),
        ),
        None => {
            println!("{text}");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn the_slack_manifest_asks_for_what_the_gateway_uses() {
        let manifest = slack_manifest("Helper");
        assert_eq!(manifest["settings"]["socket_mode_enabled"], true);
        assert_eq!(manifest["settings"]["interactivity"]["is_enabled"], true);
        let scopes: Vec<&str> = manifest["oauth_config"]["scopes"]["bot"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for needed in ["chat:write", "channels:history", "im:history", "files:read"] {
            assert!(scopes.contains(&needed), "{needed}");
        }
        assert_eq!(manifest["features"]["bot_user"]["display_name"], "Helper");
    }

    #[test]
    fn references_must_belong_to_the_vault() {
        let found = references(
            Vault::OnePassword,
            &args(&[
                "--provider-key",
                "op://P/Anthropic/credential",
                "--env",
                "GH=op://P/GitHub/token",
                "--no-test",
            ]),
        )
        .unwrap();
        assert_eq!(found[0].0, "secrets.provider_key");
        assert_eq!(
            found[1],
            ("secrets.env.GH".into(), "op://P/GitHub/token".into())
        );
        assert!(references(Vault::OnePassword, &args(&["--provider-key", "bw://x"])).is_err());
        assert!(references(Vault::Bitwarden, &args(&["--env", "=bw://x"])).is_err());
        assert!(references(Vault::Bitwarden, &args(&["--env", "A=bw://x/rm"])).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn setup_checks_the_vault_reads_and_writes_the_references() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\n[api_keys]\n",
        )
        .unwrap();
        let fake = |name: &str, body: &str| {
            let program = directory.path().join(name);
            std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            program.to_string_lossy().into_owned()
        };
        let locked = fake("bw-locked", "echo '{\"status\":\"locked\"}'");
        assert!(signed_in(Vault::Bitwarden, &locked)
            .unwrap_err()
            .contains("locked"));
        let unlocked = fake(
            "bw",
            "echo '{\"status\":\"unlocked\",\"userEmail\":\"me@example.com\"}'",
        );
        assert_eq!(
            signed_in(Vault::Bitwarden, &unlocked).unwrap(),
            "me@example.com"
        );

        let read = |reference: &str| -> Result<String, String> {
            if reference == "bw://anthropic" {
                Ok("sk-ant-secret".into())
            } else {
                Err("no such item".into())
            }
        };
        let lines = setup(
            &path,
            Vault::Bitwarden,
            &unlocked,
            &args(&["--provider-key", "bw://anthropic"]),
            &read,
        )
        .unwrap();
        assert!(lines.iter().all(|line| !line.contains("sk-ant-secret")));
        let config = Config::try_load_from(&path).unwrap();
        assert_eq!(
            config.secrets.provider_key.as_deref(),
            Some("bw://anthropic")
        );
        assert!(status(&config, &read)[0].ends_with("reads"));
        assert!(setup(
            &path,
            Vault::Bitwarden,
            &unlocked,
            &args(&["--env", "X=bw://missing"]),
            &read
        )
        .is_err());
        assert!(Config::try_load_from(&path).unwrap().secrets.env.is_empty());
    }
}
