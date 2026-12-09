//! `starlings browser`: attach the browser tools to a running browser and
//! manage the saved logins `browser_vault` fills.

use std::io::Read;

use kernel::browser::{backend, BrowserVault, VaultLogin};

/// `starlings browser` usage.
pub const USAGE: &str = "\
starlings browser — the browser the agents drive.

USAGE:
  starlings browser connect [URL]          Check a running browser's DevTools address
                                           (default http://127.0.0.1:9222)
  starlings browser connect --launch [--port N] [--profile DIR]
                                           Start [browser] executable with remote debugging
  starlings browser vault list
  starlings browser vault add NAME --host HOST [--user USER]
                                           The password is read from standard input
  starlings browser vault remove NAME

Backends, scripts, dialogs and saved logins: docs/COMPUTER_CONTROL.md.";

fn option(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1).cloned())
}

fn config() -> Result<kernel::config::Config, String> {
    kernel::config::Config::try_load()
        .map_err(|error| format!("failed to load configuration: {error}"))
}

fn vault(config: &kernel::config::Config) -> BrowserVault {
    let data_dir = config.data_dir.clone();
    BrowserVault::new(move || Some(crate::mcp::secret_store(&data_dir)))
}

async fn connect(args: &[String]) -> Result<(), String> {
    let launch = args.iter().any(|arg| arg == "--launch");
    let port: u16 = match option(args, "--port") {
        Some(port) => port.parse().map_err(|_| "--port must be a port number")?,
        None => 9222,
    };
    let address = args
        .iter()
        .find(|arg| !arg.starts_with("--") && Some(*arg) != option(args, "--port").as_ref())
        .filter(|_| !launch)
        .cloned()
        .unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
    if launch {
        let config = config()?;
        let executable = config
            .browser
            .executable
            .clone()
            .or_else(|| std::env::var_os(kernel::browser::BROWSER_EXECUTABLE_ENV).map(Into::into))
            .ok_or("set `[browser] executable` to the browser to start")?;
        let profile = option(args, "--profile").map(std::path::PathBuf::from);
        backend::launch_attachable(&executable, port, profile.as_deref())?;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    backend::discover_websocket(&address).await?;
    println!("A browser answers at {address}. Add to the configuration:\n");
    println!("[browser]\nenabled = true\nbackend = \"attach\"\ncdp_url = \"{address}\"");
    if launch {
        println!("attach_launch = true\nattach_port = {port}");
    }
    Ok(())
}

fn vault_command(args: &[String]) -> Result<(), String> {
    let config = config()?;
    let vault = vault(&config);
    match args.first().map(String::as_str) {
        None | Some("list") => {
            let logins = vault.list()?;
            if logins.is_empty() {
                println!("No saved logins.");
            }
            for login in logins {
                println!("{}  {}  {}", login.name, login.host, login.username);
            }
            Ok(())
        }
        Some("add") => {
            let name = args.get(1).ok_or("give the login a NAME")?.clone();
            let host = option(args, "--host").ok_or("--host HOST is required")?;
            let username = option(args, "--user").unwrap_or_default();
            let mut secret = String::new();
            std::io::stdin()
                .read_to_string(&mut secret)
                .map_err(|error| format!("the password could not be read: {error}"))?;
            let secret = zeroize::Zeroizing::new(secret.trim_end_matches(['\r', '\n']).to_string());
            if secret.is_empty() {
                return Err("the password on standard input is empty".into());
            }
            vault.save(
                VaultLogin {
                    name: name.clone(),
                    host,
                    username,
                },
                &secret,
            )?;
            println!("Saved login '{name}'.");
            Ok(())
        }
        Some("remove") => {
            let name = args.get(1).ok_or("name the login to remove")?;
            if vault.remove(name)? {
                println!("Removed login '{name}'.");
                Ok(())
            } else {
                Err(format!("no saved login is named '{name}'"))
            }
        }
        Some(other) => Err(format!("unknown vault command '{other}'\n\n{USAGE}")),
    }
}

/// `/browser connect|disconnect` of the chat ([`crate::slash`]).
pub struct BrowserExtension;

#[async_trait::async_trait]
impl crate::slash::ext::Extension for BrowserExtension {
    async fn run(
        &self,
        request: crate::slash::ext::Request<'_>,
    ) -> Option<crate::slash::ext::Reply> {
        let words: Vec<&str> = request.argument.split_whitespace().collect();
        let text = match words.as_slice() {
            ["connect", rest @ ..] => {
                let address = rest.first().map_or_else(
                    || "http://127.0.0.1:9222".to_string(),
                    |url| url.to_string(),
                );
                match backend::discover_websocket(&address).await {
                    Ok(_) => format!(
                        "A browser answers at {address}. To drive it, set in the configuration:\n[browser]\nenabled = true\nbackend = \"attach\"\ncdp_url = \"{address}\""
                    ),
                    Err(error) => format!("No browser answers at {address}: {error}"),
                }
            }
            ["disconnect"] => {
                request.kernel.browser().close_agent(request.thread).await;
                "The agent's browser session is closed; an attached browser keeps running.".into()
            }
            _ => return None,
        };
        Some(crate::slash::ext::Reply::text(text))
    }
}

/// Run `starlings browser ARGS`.
pub async fn run(args: &[String]) -> i32 {
    let result = match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            return 0;
        }
        Some("connect") => connect(&args[1..]).await,
        Some("vault") => vault_command(&args[1..]),
        Some(other) => Err(format!("unknown browser command '{other}'\n\n{USAGE}")),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("starlings browser: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn options_are_read_by_name() {
        let args: Vec<String> = ["--port", "9333", "--profile", "/tmp/p"]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        assert_eq!(option(&args, "--port").as_deref(), Some("9333"));
        assert_eq!(option(&args, "--host"), None);
    }

    #[test]
    fn a_saved_login_is_listed_without_its_password() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().to_path_buf();
        let vault = BrowserVault::new(move || {
            Some(Arc::new(kernel::mcp::McpManager::file_secret_store(&root))
                as Arc<dyn kernel::mcp::secrets::McpSecretStore>)
        });
        vault
            .save(
                VaultLogin {
                    name: "work".into(),
                    host: "example.com".into(),
                    username: "me".into(),
                },
                "s3cret",
            )
            .unwrap();
        let listed = serde_json::to_string(&vault.list().unwrap()).unwrap();
        assert!(listed.contains("work") && !listed.contains("s3cret"));
    }
}
