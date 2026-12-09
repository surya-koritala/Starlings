//! `[secrets]`: keys read from 1Password or Bitwarden through their
//! command-line programs, so they never sit in the configuration file.

use std::process::{Command, Stdio};

use kernel::config::Config;

/// The program and arguments that print the secret `reference` names.
pub fn command_for(reference: &str) -> Result<(String, Vec<String>), String> {
    if reference.starts_with("op://") {
        return Ok((
            "op".into(),
            vec!["read".into(), "--no-newline".into(), reference.into()],
        ));
    }
    if let Some(rest) = reference.strip_prefix("bw://") {
        let (item, field) = rest.split_once('/').unwrap_or((rest, "password"));
        if item.is_empty() || !matches!(field, "password" | "username" | "totp" | "notes") {
            return Err(format!(
                "'{reference}': use bw://ITEM or bw://ITEM/password|username|totp|notes"
            ));
        }
        return Ok(("bw".into(), vec!["get".into(), field.into(), item.into()]));
    }
    Err(format!(
        "'{reference}' is not a secret reference: use op://VAULT/ITEM/FIELD or bw://ITEM[/FIELD]"
    ))
}

/// Read one secret with `program` (`op`, `bw`, or a stand-in in tests).
pub fn read_with(program: &str, arguments: &[String]) -> Result<String, String> {
    let output = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run {program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} could not read the secret: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let secret = String::from_utf8_lossy(&output.stdout)
        .trim_end_matches(['\r', '\n'])
        .to_string();
    if secret.is_empty() {
        return Err(format!("{program} returned an empty secret"));
    }
    Ok(secret)
}

/// Read the secret `reference` names.
pub fn read(reference: &str) -> Result<String, String> {
    let (program, arguments) = command_for(reference)?;
    read_with(&program, &arguments)
}

/// Fill the provider key and environment variables `[secrets]` names.
/// A secret that cannot be read is reported on standard error and left out.
pub fn apply(config: &mut Config) {
    for (name, reference) in config.secrets.env.clone() {
        if std::env::var_os(&name).is_some() {
            continue;
        }
        match read(&reference) {
            Ok(secret) => std::env::set_var(&name, secret),
            Err(error) => eprintln!("starlings: [secrets] env {name}: {error}"),
        }
    }
    if let Some(reference) = config.secrets.provider_key.clone() {
        let provider = config.llm_provider.clone();
        if provider.is_empty() || config.get_api_key(&provider).is_some() {
            return;
        }
        match read(&reference) {
            Ok(key) => config.set_api_key(&provider, key),
            Err(error) => eprintln!("starlings: [secrets] provider_key: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_name_the_right_program_and_never_a_shell() {
        assert_eq!(
            command_for("op://Private/Anthropic/credential").unwrap(),
            (
                "op".to_string(),
                vec![
                    "read".to_string(),
                    "--no-newline".into(),
                    "op://Private/Anthropic/credential".into()
                ]
            )
        );
        assert_eq!(
            command_for("bw://anthropic").unwrap().1,
            vec!["get", "password", "anthropic"]
        );
        assert_eq!(
            command_for("bw://anthropic/notes").unwrap().1,
            vec!["get", "notes", "anthropic"]
        );
        assert!(command_for("bw://x/rm -rf").is_err());
        assert!(command_for("sk-plain-key").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_secret_is_read_from_the_program_output_and_failures_are_errors() {
        assert_eq!(
            read_with("printf", &["s3cret\\n".into()]).unwrap(),
            "s3cret"
        );
        assert!(read_with("false", &[]).is_err());
        assert!(read_with("/nonexistent/op", &[]).is_err());
    }
}
