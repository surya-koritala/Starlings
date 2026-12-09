//! Sign-ins another agent tool left on this machine. Read only when
//! `[auth] adopt_external_logins` and `[auth] subscription_sign_in` are both
//! on; both are off by default (see `docs/AUTH.md`). The files are never
//! written: the tool that owns a sign-in refreshes it.

use std::path::{Path, PathBuf};

use super::oauth::TokenSet;

/// Where the files are looked for: `STARLINGS_EXTERNAL_LOGIN_HOME`, else
/// the home directory.
pub fn home() -> Option<PathBuf> {
    std::env::var_os("STARLINGS_EXTERNAL_LOGIN_HOME")
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

fn read(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The sign-in for `provider` found under `home`, with the file it came
/// from. `anthropic`: `.claude/.credentials.json`. `openai-codex`:
/// `.codex/auth.json`.
pub fn find(provider: &str, home: &Path) -> Option<(TokenSet, PathBuf)> {
    match provider {
        "anthropic" => {
            let path = home.join(".claude").join(".credentials.json");
            let file = read(&path)?;
            let login = &file["claudeAiOauth"];
            let tokens = TokenSet {
                access_token: login["accessToken"].as_str()?.to_string(),
                // The owning tool refreshes; its refresh token is not used.
                refresh_token: None,
                // Milliseconds in the file.
                expires_at: login["expiresAt"].as_i64().map(|millis| millis / 1000),
                id_token: None,
                scope: None,
            };
            Some((tokens, path))
        }
        "openai-codex" => {
            let path = home.join(".codex").join("auth.json");
            let file = read(&path)?;
            let login = &file["tokens"];
            let tokens = TokenSet {
                access_token: login["access_token"].as_str()?.to_string(),
                refresh_token: None,
                expires_at: None,
                id_token: login["id_token"].as_str().map(str::to_string),
                scope: login["account_id"]
                    .as_str()
                    .map(|id| format!("account:{id}")),
            };
            Some((tokens, path))
        }
        _ => None,
    }
    .filter(|(tokens, _)| !tokens.access_token.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_files_are_read_and_a_missing_one_is_none() {
        let home = tempfile::tempdir().unwrap();
        assert!(find("anthropic", home.path()).is_none());
        std::fs::create_dir_all(home.path().join(".claude")).unwrap();
        std::fs::write(
            home.path().join(".claude/.credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"at-1","refreshToken":"rt-1","expiresAt":1900000000000}}"#,
        )
        .unwrap();
        let (tokens, path) = find("anthropic", home.path()).unwrap();
        assert_eq!(tokens.access_token, "at-1");
        assert_eq!(tokens.expires_at, Some(1_900_000_000));
        assert_eq!(tokens.refresh_token, None);
        assert!(path.ends_with(".claude/.credentials.json"));

        std::fs::create_dir_all(home.path().join(".codex")).unwrap();
        std::fs::write(
            home.path().join(".codex/auth.json"),
            r#"{"tokens":{"access_token":"at-2","account_id":"acct-9"}}"#,
        )
        .unwrap();
        let (tokens, _) = find("openai-codex", home.path()).unwrap();
        assert_eq!(tokens.scope.as_deref(), Some("account:acct-9"));
        assert!(find("openrouter", home.path()).is_none());
    }
}
