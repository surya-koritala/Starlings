//! Hosted app connectors: well-known services that run a remote MCP server
//! and sign in with an account, and the accounts connected to them.
//!
//! A connected account is an ordinary `[[mcp.servers]]` entry with
//! `connector = "<app>"`, named `<app>` or `<app>-<alias>`, so it runs,
//! is confined and is approved like any other MCP server. `starlings
//! connectors` manages accounts from the terminal; the `list_connections`
//! and `manage_connections` tools do the same from a conversation, where
//! every change waits for the user's approval and a sign-in is a link the
//! user opens.

use std::sync::Arc;

use serde_json::{json, Value};

use super::{McpManager, McpOAuthConfig, McpServerConfig, McpTransport};

/// How a connector's account signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account {
    /// OAuth in the browser (the server registers the client itself).
    OAuth,
    /// A token the user creates on the service, kept in a variable.
    Token(&'static str),
}

/// One hosted service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connector {
    pub name: &'static str,
    pub description: &'static str,
    pub url: &'static str,
    /// Speaks the older HTTP+SSE transport.
    pub sse: bool,
    pub account: Account,
}

const fn oauth(name: &'static str, description: &'static str, url: &'static str) -> Connector {
    Connector {
        name,
        description,
        url,
        sse: false,
        account: Account::OAuth,
    }
}

/// The catalog, by name. Every entry needs an account with the service.
pub const CONNECTORS: &[Connector] = &[
    Connector {
        sse: true,
        ..oauth(
            "asana",
            "Asana tasks and projects",
            "https://mcp.asana.com/sse",
        )
    },
    Connector {
        sse: true,
        ..oauth(
            "atlassian",
            "Jira issues and Confluence pages",
            "https://mcp.atlassian.com/v1/sse",
        )
    },
    oauth(
        "cloudflare",
        "Cloudflare Workers, storage and settings",
        "https://bindings.mcp.cloudflare.com/mcp",
    ),
    Connector {
        account: Account::Token("GITHUB_PERSONAL_ACCESS_TOKEN"),
        ..oauth(
            "github",
            "GitHub repositories, issues and pull requests",
            "https://api.githubcopilot.com/mcp/",
        )
    },
    oauth(
        "huggingface",
        "Hugging Face models, datasets and Spaces",
        "https://huggingface.co/mcp",
    ),
    oauth(
        "intercom",
        "Intercom conversations and contacts",
        "https://mcp.intercom.com/mcp",
    ),
    oauth(
        "linear",
        "Linear issues and projects",
        "https://mcp.linear.app/mcp",
    ),
    oauth(
        "notion",
        "Notion pages and databases",
        "https://mcp.notion.com/mcp",
    ),
    oauth(
        "paypal",
        "PayPal invoices and transactions",
        "https://mcp.paypal.com/mcp",
    ),
    oauth(
        "sentry",
        "Sentry issues and events",
        "https://mcp.sentry.dev/mcp",
    ),
    Connector {
        sse: true,
        ..oauth(
            "square",
            "Square payments, orders and catalog",
            "https://mcp.squareup.com/sse",
        )
    },
    oauth(
        "stripe",
        "Stripe payments and customers",
        "https://mcp.stripe.com",
    ),
    oauth(
        "supabase",
        "Supabase projects, databases and functions",
        "https://mcp.supabase.com/mcp",
    ),
    oauth(
        "vercel",
        "Vercel projects and deployments",
        "https://mcp.vercel.com",
    ),
    Connector {
        sse: true,
        ..oauth(
            "webflow",
            "Webflow sites and CMS collections",
            "https://mcp.webflow.com/sse",
        )
    },
];

/// The connector called `name`.
pub fn find(name: &str) -> Option<&'static Connector> {
    CONNECTORS.iter().find(|connector| connector.name == name)
}

/// The server name of an account: `app`, or `app-alias`.
pub fn account_name(app: &str, alias: Option<&str>) -> Result<String, String> {
    let name = match alias.map(str::trim).filter(|alias| !alias.is_empty()) {
        Some(alias) => format!("{app}-{alias}"),
        None => app.to_string(),
    };
    if super::valid_server_name(&name) {
        Ok(name)
    } else {
        Err(format!(
            "'{name}' cannot name an account: use lower-case letters, digits and '-'"
        ))
    }
}

impl Connector {
    /// Whether signing in is OAuth in the browser.
    pub fn signs_in(&self) -> bool {
        self.account == Account::OAuth
    }

    /// The `[[mcp.servers]]` entry of an account called `name`.
    pub fn server(&self, name: &str) -> Result<McpServerConfig, String> {
        let url = reqwest::Url::parse(self.url).map_err(|error| error.to_string())?;
        let mut server = McpServerConfig {
            name: name.to_string(),
            transport: if self.sse {
                McpTransport::Sse
            } else {
                McpTransport::Http
            },
            url: Some(self.url.to_string()),
            allowed_hosts: vec![url.host_str().unwrap_or_default().to_string()],
            connector: Some(self.name.to_string()),
            ..Default::default()
        };
        match self.account {
            Account::OAuth => server.oauth = Some(McpOAuthConfig::default()),
            Account::Token(variable) => server.bearer_token_env = Some(variable.to_string()),
        }
        server.validate()?;
        Ok(server)
    }
}

/// The accounts of `app` among `servers` (every connector's with `None`).
pub fn accounts<'a>(
    servers: &'a [McpServerConfig],
    app: Option<&str>,
) -> impl Iterator<Item = &'a McpServerConfig> + 'a {
    let app = app.map(str::to_string);
    servers.iter().filter(move |server| {
        server
            .connector
            .as_deref()
            .is_some_and(|connector| app.as_deref().is_none_or(|app| app == connector))
    })
}

/// The account of `app` called `which` (its name or its alias); the only
/// one when `which` is `None`.
pub fn account<'a>(
    servers: &'a [McpServerConfig],
    app: &str,
    which: Option<&str>,
) -> Result<&'a McpServerConfig, String> {
    let mine: Vec<&McpServerConfig> = accounts(servers, Some(app)).collect();
    match which {
        Some(which) => mine
            .into_iter()
            .find(|server| server.name == which || server.name == format!("{app}-{which}"))
            .ok_or_else(|| format!("{app} has no account '{which}'")),
        None => match mine.as_slice() {
            [only] => Ok(only),
            [] => Err(format!("{app} has no connected account")),
            _ => Err(format!(
                "{app} has several accounts ({}); name one",
                mine.iter()
                    .map(|server| server.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        },
    }
}

/// Where connector accounts are written: the configuration file.
pub trait ConnectionStore: Send + Sync {
    /// The `[[mcp.servers]]` entries as written now.
    fn servers(&self) -> Result<Vec<McpServerConfig>, String>;
    /// Add `server`, or replace the entry of the same name.
    fn save(&self, server: &McpServerConfig) -> Result<(), String>;
    /// Remove the entry called `name`; whether there was one.
    fn remove(&self, name: &str) -> Result<bool, String>;
}

fn signed_in(manager: &McpManager, server: &McpServerConfig) -> bool {
    match server.bearer_token_env.as_deref() {
        Some(variable) => {
            std::env::var(variable).is_ok_and(|value| !value.is_empty())
                || manager
                    .secret_store()
                    .load(&server.name, &format!("env:{variable}"))
                    .is_ok_and(|value| value.is_some())
        }
        None => manager
            .secret_store()
            .load(&server.name, super::secrets::OAUTH_KEY)
            .is_ok_and(|value| value.is_some()),
    }
}

/// One account, for a listing.
pub fn describe(manager: &McpManager, server: &McpServerConfig) -> Value {
    json!({
        "app": server.connector,
        "account": server.name,
        "enabled": server.enabled,
        "signed_in": signed_in(manager, server),
    })
}

fn text(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn servers(manager: &McpManager) -> Vec<McpServerConfig> {
    manager
        .connection_store()
        .and_then(|store| store.servers().ok())
        .unwrap_or_else(|| manager.config().servers)
}

/// `list_connections`: the catalog with each app's accounts.
pub fn list(manager: &McpManager, params: &Value) -> Value {
    let servers = servers(manager);
    let only = text(params, "app");
    let apps: Vec<Value> = CONNECTORS
        .iter()
        .filter(|connector| only.as_deref().is_none_or(|app| app == connector.name))
        .map(|connector| {
            json!({
                "app": connector.name,
                "description": connector.description,
                "sign_in": match connector.account {
                    Account::OAuth => "oauth".to_string(),
                    Account::Token(variable) => format!("token in {variable}"),
                },
                "accounts": accounts(&servers, Some(connector.name))
                    .map(|server| describe(manager, server))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "connectors": apps })
}

/// Apply the entries written now (`after`); a running server that was not
/// in the file before the change (`before`), such as a plugin's, is kept.
async fn apply(
    manager: &Arc<McpManager>,
    before: &[McpServerConfig],
    after: Vec<McpServerConfig>,
) -> Result<(), String> {
    let mut config = manager.config();
    let kept: Vec<McpServerConfig> = config
        .servers
        .iter()
        .filter(|server| !before.iter().any(|written| written.name == server.name))
        .filter(|server| !after.iter().any(|written| written.name == server.name))
        .cloned()
        .collect();
    config.servers = after;
    config.servers.extend(kept);
    manager.reload_keeping_namespaces(config).await.map(|_| ())
}

/// `manage_connections`: `connect`, `reconnect`, `rename` or `disconnect`.
pub async fn manage(manager: &Arc<McpManager>, params: &Value) -> Result<Value, String> {
    let store = manager.connection_store().ok_or(
        "connections cannot be changed here (no configuration file); use `starlings connectors`",
    )?;
    let action = text(params, "action").ok_or("`action` is required")?;
    let app = text(params, "app").ok_or("`app` is required")?;
    let connector = find(&app)
        .ok_or_else(|| format!("'{app}' is not a known connector; list_connections shows them"))?;
    let alias = text(params, "alias");
    let current = store.servers()?;
    match action.as_str() {
        "connect" | "reconnect" => {
            let server = if action == "connect" {
                let name = account_name(connector.name, alias.as_deref())?;
                if current.iter().any(|server| server.name == name) {
                    return Err(format!(
                        "'{name}' exists; use action reconnect, or give another alias"
                    ));
                }
                let server = connector.server(&name)?;
                store.save(&server)?;
                apply(manager, &current, store.servers()?).await?;
                server
            } else {
                account(&current, connector.name, alias.as_deref())?.clone()
            };
            if let Account::Token(variable) = connector.account {
                return Ok(json!({
                    "account": server.name,
                    "status": "added",
                    "next": format!("{} signs in with a token: the user sets {variable} for Starlings, or stores it with `starlings connectors connect {} --reconnect --token-stdin`; then the tools appear.", connector.name, connector.name),
                }));
            }
            let pending = super::oauth::start_login(&server, &manager.sandbox_settings(), None)
                .await
                .map_err(|error| format!("the sign-in could not start: {error}"))?;
            let url = pending.url().to_string();
            let name = server.name.clone();
            let weak = Arc::downgrade(manager);
            tokio::spawn(async move {
                let finished = pending.finish(super::oauth::LOGIN_TIMEOUT).await;
                let Some(manager) = weak.upgrade() else {
                    return;
                };
                match finished
                    .and_then(|tokens| tokens.save(manager.secret_store().as_ref(), &name))
                {
                    Ok(()) => {
                        let _ = manager.restart(Some(&name)).await;
                    }
                    Err(error) => {
                        tracing::warn!(account = %name, "connector sign-in failed: {error}")
                    }
                }
            });
            Ok(json!({
                "account": server.name,
                "status": "waiting for sign-in",
                "sign_in_url": url,
                "next": format!("Ask the user to open the link on this computer within {} minutes and approve; the account's tools appear once they do.", super::oauth::LOGIN_TIMEOUT.as_secs() / 60),
            }))
        }
        "rename" => {
            let server = account(&current, connector.name, alias.as_deref())?.clone();
            let to = text(params, "to").ok_or("`to` (the new alias) is required")?;
            let name = account_name(connector.name, Some(&to))?;
            if current.iter().any(|other| other.name == name) {
                return Err(format!("'{name}' exists"));
            }
            move_credentials(manager, &server.name, &name, &server)?;
            store.save(&McpServerConfig {
                name: name.clone(),
                ..server.clone()
            })?;
            store.remove(&server.name)?;
            apply(manager, &current, store.servers()?).await?;
            Ok(json!({ "account": name, "status": "renamed", "from": server.name }))
        }
        "disconnect" => {
            let server = account(&current, connector.name, alias.as_deref())?.clone();
            store.remove(&server.name)?;
            let _ = manager
                .secret_store()
                .delete(&server.name, super::secrets::OAUTH_KEY);
            apply(manager, &current, store.servers()?).await?;
            Ok(json!({ "account": server.name, "status": "disconnected" }))
        }
        other => Err(format!(
            "unknown action '{other}': connect, reconnect, rename or disconnect"
        )),
    }
}

/// Copy an account's stored sign-in and token to its new name, then remove
/// the old ones.
pub fn move_credentials(
    manager: &McpManager,
    from: &str,
    to: &str,
    server: &McpServerConfig,
) -> Result<(), String> {
    let store = manager.secret_store();
    let mut keys = vec![super::secrets::OAUTH_KEY.to_string()];
    if let Some(variable) = &server.bearer_token_env {
        keys.push(format!("env:{variable}"));
    }
    for key in keys {
        if let Some(value) = store.load(from, &key)? {
            store.store(to, &key, &value)?;
            store.delete(from, &key)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Memory(Mutex<Vec<McpServerConfig>>);

    impl ConnectionStore for Memory {
        fn servers(&self) -> Result<Vec<McpServerConfig>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, server: &McpServerConfig) -> Result<(), String> {
            let mut servers = self.0.lock().unwrap();
            servers.retain(|other| other.name != server.name);
            servers.push(server.clone());
            Ok(())
        }
        fn remove(&self, name: &str) -> Result<bool, String> {
            let mut servers = self.0.lock().unwrap();
            let before = servers.len();
            servers.retain(|server| server.name != name);
            Ok(servers.len() != before)
        }
    }

    fn manager() -> Arc<McpManager> {
        McpManager::new(
            Arc::new(crate::tools::ToolRegistry::new()),
            Arc::new(crate::syscall_gate::SyscallGate::unconfined()),
            Arc::new(crate::sandbox::SandboxManagerImpl::new()),
            std::env::temp_dir().join(format!("starlings-connectors-{}", uuid::Uuid::new_v4())),
        )
    }

    #[test]
    fn every_connector_makes_a_valid_account() {
        let mut names = std::collections::HashSet::new();
        for connector in CONNECTORS {
            assert!(names.insert(connector.name));
            let server = connector.server(connector.name).unwrap();
            assert_eq!(server.connector.as_deref(), Some(connector.name));
            assert_eq!(server.oauth.is_some(), connector.signs_in());
        }
        assert_eq!(account_name("linear", Some("work")).unwrap(), "linear-work");
        assert!(account_name("linear", Some("Not Valid!")).is_err());
    }

    #[tokio::test]
    async fn accounts_are_added_renamed_listed_and_removed() {
        let manager = manager();
        let store = Arc::new(Memory::default());
        manager.set_connection_store(store.clone());
        // A token connector needs no sign-in round trip.
        let added = manage(
            &manager,
            &json!({"action": "connect", "app": "github", "alias": "work"}),
        )
        .await
        .unwrap();
        assert_eq!(added["account"], "github-work");
        assert!(added["next"]
            .as_str()
            .unwrap()
            .contains("GITHUB_PERSONAL_ACCESS_TOKEN"));
        assert!(manage(
            &manager,
            &json!({"action": "connect", "app": "github", "alias": "work"})
        )
        .await
        .is_err());
        manager
            .secret_store()
            .store("github-work", "env:GITHUB_PERSONAL_ACCESS_TOKEN", "t")
            .unwrap();
        let listed = list(&manager, &json!({"app": "github"}));
        assert_eq!(
            listed["connectors"][0]["accounts"][0]["account"],
            "github-work"
        );
        assert_eq!(listed["connectors"][0]["accounts"][0]["signed_in"], true);
        assert_eq!(manager.config().servers.len(), 1);

        let renamed = manage(
            &manager,
            &json!({"action": "rename", "app": "github", "alias": "work", "to": "job"}),
        )
        .await
        .unwrap();
        assert_eq!(renamed["account"], "github-job");
        assert!(manager
            .secret_store()
            .load("github-job", "env:GITHUB_PERSONAL_ACCESS_TOKEN")
            .unwrap()
            .is_some());
        assert_eq!(manager.config().servers[0].name, "github-job");

        manage(&manager, &json!({"action": "disconnect", "app": "github"}))
            .await
            .unwrap();
        assert!(store.servers().unwrap().is_empty());
        assert!(manager.config().servers.is_empty());
        assert!(
            manage(&manager, &json!({"action": "disconnect", "app": "github"}))
                .await
                .is_err()
        );
        assert!(
            manage(&manager, &json!({"action": "connect", "app": "nope"}))
                .await
                .is_err()
        );
    }
}
