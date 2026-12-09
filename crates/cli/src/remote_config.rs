//! `[config_backend]`: a configuration document kept on a server (a team's
//! shared settings) and fetched into `remote-config.toml` beside the
//! configuration file. The local file always wins; the remote one fills in
//! what it leaves unset (`kernel::config::effective_configuration_text`).

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

/// `[config_backend]` of the local configuration file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ConfigBackend {
    /// `https://` address of a TOML document. Empty: no backend.
    pub url: String,
    /// Variable holding a bearer token sent with the request.
    pub bearer_token_env: Option<String>,
    /// Hours between fetches at start-up (default 1); 0 fetches every start.
    pub refresh_hours: Option<u64>,
}

impl ConfigBackend {
    /// `[config_backend]` of the local file at `path` (never the merged
    /// text: the remote side cannot choose the backend).
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let table: toml::Table = text
            .parse()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        match table.get("config_backend") {
            Some(section) => section
                .clone()
                .try_into()
                .map_err(|error| format!("invalid [config_backend]: {error}")),
            None => Ok(Self::default()),
        }
    }
}

/// `text` as a backend address: `https`, or `http` to exactly `localhost`,
/// `127.0.0.1` or `[::1]`; never with a user name or password in it.
pub fn backend_url(text: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(text.trim())
        .map_err(|error| format!("[config_backend] url: {error}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("[config_backend] url may not carry a user name or password".into());
    }
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match url.scheme() {
        "https" => Ok(url),
        "http" if local => Ok(url),
        _ => Err(
            "the configuration backend must be an https:// address (or http:// to localhost)"
                .into(),
        ),
    }
}

/// The keys of the cached remote document that wait for `config
/// trust-remote`, and its digest.
pub fn held_keys(path: &Path) -> Result<(Vec<String>, String), String> {
    let cache = path.with_file_name(kernel::config::REMOTE_CONFIG_FILE);
    let text = std::fs::read_to_string(&cache).map_err(|error| {
        format!(
            "{}: {error} (run `starlings config pull` first)",
            cache.display()
        )
    })?;
    let table: toml::Table = text
        .parse()
        .map_err(|error| format!("{}: {error}", cache.display()))?;
    Ok((
        kernel::config::remote_config_held_keys(&table),
        kernel::config::remote_config_digest(&text),
    ))
}

/// Trust the cached remote document as it is now: its held keys apply
/// until it changes.
pub fn trust(path: &Path) -> Result<Vec<String>, String> {
    let (held, digest) = held_keys(path)?;
    std::fs::write(
        path.with_file_name(kernel::config::REMOTE_CONFIG_TRUST_FILE),
        digest,
    )
    .map_err(|error| error.to_string())?;
    Ok(held)
}

/// Fetch the backend's document into the cache beside `path`. Returns the
/// cache's path and size. A document that is not valid configuration is
/// refused and the old cache kept.
pub async fn pull(path: &Path) -> Result<(std::path::PathBuf, usize), String> {
    let backend = ConfigBackend::load(path)?;
    if backend.url.trim().is_empty() {
        return Err("no [config_backend] url is set in the configuration file".into());
    }
    let url = backend_url(&backend.url)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .user_agent(concat!("starlings/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| error.to_string())?;
    let mut request = client.get(url);
    if let Some(variable) = &backend.bearer_token_env {
        let token = std::env::var(variable)
            .map_err(|_| format!("{variable} (the backend's token) is not set"))?;
        request = request.bearer_auth(token.trim());
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("{}: {error}", backend.url))?;
    if !response.status().is_success() {
        return Err(format!(
            "{}: HTTP {}",
            backend.url,
            response.status().as_u16()
        ));
    }
    let text = response
        .text()
        .await
        .map_err(|error| format!("{}: {error}", backend.url))?;
    if text.len() > 1024 * 1024 {
        return Err("the remote configuration is larger than 1 MiB".into());
    }
    text.parse::<toml::Table>()
        .map_err(|error| format!("the remote configuration is not valid TOML: {error}"))?;
    let cache = path.with_file_name(kernel::config::REMOTE_CONFIG_FILE);
    if let Some(parent) = cache.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = cache.with_extension(format!("toml.{}", std::process::id()));
    let previous = cache.with_extension(format!("toml.previous.{}", std::process::id()));
    std::fs::write(&temporary, &text).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    let had_previous = std::fs::rename(&cache, &previous).is_ok();
    std::fs::rename(&temporary, &cache).map_err(|error| error.to_string())?;
    // The merged configuration must still load; otherwise keep the old copy.
    if let Err(error) = kernel::config::Config::try_load_from(path) {
        let _ = std::fs::remove_file(&cache);
        if had_previous {
            let _ = std::fs::rename(&previous, &cache);
        }
        return Err(format!("the remote configuration is not valid: {error}"));
    }
    let _ = std::fs::remove_file(&previous);
    Ok((cache, text.len()))
}

/// Fetch when a backend is set and the cache is older than
/// `refresh_hours`; a failure keeps the old cache and is returned as a
/// note. Called before the configuration is loaded at start-up.
pub async fn refresh_if_due(path: &Path) -> Option<String> {
    let backend = ConfigBackend::load(path).ok()?;
    if backend.url.trim().is_empty() {
        return None;
    }
    let period = Duration::from_secs(backend.refresh_hours.unwrap_or(1).saturating_mul(3600));
    let age = std::fs::metadata(path.with_file_name(kernel::config::REMOTE_CONFIG_FILE))
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok());
    if age.is_some_and(|age| age < period) {
        return None;
    }
    match pull(path).await {
        Ok(_) => None,
        Err(error) => Some(format!("remote configuration not refreshed: {error}")),
    }
}

/// `starlings config pull` and `starlings config trust-remote`.
pub async fn pull_command(trust_it: bool) -> i32 {
    let path = kernel::config::config_file_path();
    if trust_it {
        return match trust(&path) {
            Ok(held) => {
                println!(
                    "Trusted the remote configuration as it is now{}. A changed document is held again.",
                    if held.is_empty() {
                        String::new()
                    } else {
                        format!("; these now apply: {}", held.join(", "))
                    }
                );
                0
            }
            Err(error) => {
                eprintln!(
                    "starlings config trust-remote: {}",
                    kernel::mcp::printable(&error)
                );
                1
            }
        };
    }
    match pull(&path).await {
        Ok((cache, bytes)) => {
            println!(
                "Fetched {bytes} bytes into {}. The local file still wins for every key it sets.",
                cache.display()
            );
            if let Ok((held, _)) = held_keys(&path) {
                if !held.is_empty() {
                    println!(
                        "Held until you trust them (they can run programs, reach addresses or raise privileges): {}.\nRead {} and run `starlings config trust-remote` to apply them.",
                        kernel::mcp::printable(&held.join(", ")),
                        cache.display()
                    );
                }
            }
            0
        }
        Err(error) => {
            eprintln!("starlings config pull: {}", kernel::mcp::printable(&error));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_pull_caches_valid_configuration_and_refuses_the_rest() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/team.toml"))
            .and(header("authorization", "Bearer team-secret"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string("default_model = \"team-model\"\n"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/broken.toml"))
            .respond_with(ResponseTemplate::new(200).set_body_string("default_model = [\n"))
            .mount(&server)
            .await;
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        let variable = format!("STARLINGS_TEST_BACKEND_TOKEN_{}", std::process::id());
        std::env::set_var(&variable, "team-secret");
        std::fs::write(
            &config,
            format!("llm_provider = \"anthropic\"\ndata_dir = \"/tmp/starlings-test\"\n[api_keys]\n[config_backend]\nurl = \"{}/team.toml\"\nbearer_token_env = \"{variable}\"\n", server.uri()),
        )
        .unwrap();
        let (cache, _) = pull(&config).await.unwrap();
        assert!(std::fs::read_to_string(cache)
            .unwrap()
            .contains("team-model"));
        assert_eq!(
            kernel::config::Config::try_load_from(&config)
                .unwrap()
                .default_model,
            "team-model"
        );
        // Fresh cache: nothing is fetched again.
        assert_eq!(refresh_if_due(&config).await, None);
        std::fs::write(
            &config,
            format!("[config_backend]\nurl = \"{}/broken.toml\"\n", server.uri()),
        )
        .unwrap();
        assert!(pull(&config).await.unwrap_err().contains("not valid"));
        std::fs::write(
            &config,
            "[config_backend]\nurl = \"http://plain.example/x.toml\"\n",
        )
        .unwrap();
        assert!(pull(&config).await.unwrap_err().contains("https"));
    }

    #[test]
    fn only_https_or_exact_loopback_addresses_without_credentials_pass() {
        for good in [
            "https://config.example/x.toml",
            "http://localhost:8080/x.toml",
            "http://127.0.0.1/x.toml",
            "http://[::1]:9/x.toml",
        ] {
            assert!(backend_url(good).is_ok(), "{good}");
        }
        for bad in [
            "http://localhost.evil.com/x.toml",
            "http://127.0.0.1.evil.com/x.toml",
            "http://config.example/x.toml",
            "https://user:pass@config.example/x.toml",
            "https://token@config.example/x.toml",
            "file:///etc/passwd",
            "ftp://config.example/x",
        ] {
            assert!(backend_url(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/moved.toml"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("location", "https://evil.example/steal"),
            )
            .mount(&server)
            .await;
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        std::fs::write(
            &config,
            format!("[config_backend]\nurl = \"{}/moved.toml\"\n", server.uri()),
        )
        .unwrap();
        assert!(pull(&config).await.unwrap_err().contains("302"));
    }
}
