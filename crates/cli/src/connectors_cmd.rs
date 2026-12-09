//! `starlings connectors`: hosted app connectors and their accounts.
//!
//! An account is an `[[mcp.servers]]` entry made from the connector catalog
//! (`kernel::mcp::connectors`) with `connector = "<app>"`; connecting signs
//! in with the same OAuth flows as `starlings mcp login`.

use std::io::BufRead;

use kernel::mcp::connectors::{self, Account, CONNECTORS};
use kernel::mcp::secrets::{ENV_KEY_PREFIX, OAUTH_KEY};
use kernel::mcp::McpServerConfig;
use serde_json::json;
use starlings_i18n::t;

use super::{
    confirm, fail, interactive, login, print_json, take_flag, take_option, Context, SignIn,
};

pub(super) const USAGE: &str = "\
Usage:
  starlings connectors list                  Every connector and its connected accounts
  starlings connectors accounts [APP] [--all]
                                             Connected accounts (--all: also disabled ones)
  starlings connectors connect APP [--alias NAME] [--reconnect] [--force]
                                   [--no-browser|--paste|--device] [--token-stdin]
                                             Connect an account (sign in in the browser);
                                             --reconnect repairs one that stopped working
  starlings connectors rename APP NAME --to NEW
                                             Rename an account (its sign-in moves with it)
  starlings connectors disconnect APP [--alias NAME] [--yes]
                                             Remove an account and its sign-in
Options: --config PATH, --json. Accounts are MCP servers: `starlings mcp` shows them too.
See docs/CONNECTORS.md.";

fn signed_in(context: &Context, server: &McpServerConfig) -> bool {
    match &server.bearer_token_env {
        Some(variable) => {
            std::env::var(variable).is_ok_and(|value| !value.is_empty())
                || context
                    .store
                    .load(&server.name, &format!("{ENV_KEY_PREFIX}{variable}"))
                    .is_ok_and(|value| value.is_some())
        }
        None => context
            .store
            .load(&server.name, OAUTH_KEY)
            .is_ok_and(|value| value.is_some()),
    }
}

fn sign_in_kind(account: Account) -> String {
    match account {
        Account::OAuth => "OAuth in the browser".into(),
        Account::Token(variable) => format!("a token in {variable}"),
    }
}

fn servers(context: &Context) -> Result<Vec<McpServerConfig>, String> {
    Ok(context.file()?.mcp()?.servers)
}

/// Run `starlings connectors ...` (`argv[1]` is `connectors`).
pub(super) async fn run(argv: &[String]) -> i32 {
    let mut args: Vec<String> = argv.iter().skip(2).cloned().collect();
    let config = match take_option(&mut args, "--config") {
        Ok(config) => config.map(std::path::PathBuf::from),
        Err(error) => {
            eprintln!("starlings connectors: {error}\n\n{USAGE}");
            return 2;
        }
    };
    let json = take_flag(&mut args, "--json");
    let command = args.first().cloned().unwrap_or_else(|| "list".into());
    if matches!(command.as_str(), "help" | "--help" | "-h") {
        println!("{USAGE}");
        return 0;
    }
    let context = match Context::load(config) {
        Ok(context) => context,
        Err(error) => return fail(error),
    };
    let mut rest: Vec<String> = args.iter().skip(1).cloned().collect();
    let usage = |message: String| {
        eprintln!("starlings connectors: {message}\n\n{USAGE}");
        2
    };
    let current = match servers(&context) {
        Ok(servers) => servers,
        Err(error) => return fail(error),
    };
    let app_of = |rest: &[String]| -> Result<&'static connectors::Connector, String> {
        let name = rest
            .iter()
            .find(|arg| !arg.starts_with('-'))
            .ok_or("name an APP (`starlings connectors list` shows them)")?;
        connectors::find(name).ok_or_else(|| format!("'{name}' is not a known connector"))
    };
    match command.as_str() {
        "list" | "ls" => {
            let rows: Vec<_> = CONNECTORS
                .iter()
                .map(|connector| {
                    let accounts: Vec<String> =
                        connectors::accounts(&current, Some(connector.name))
                            .map(|server| server.name.clone())
                            .collect();
                    (connector, accounts)
                })
                .collect();
            if json {
                return print_json(
                    &rows
                        .iter()
                        .map(|(connector, accounts)| {
                            json!({"app": connector.name, "description": connector.description,
                                "url": connector.url, "sign_in": sign_in_kind(connector.account),
                                "needs_account": true, "accounts": accounts})
                        })
                        .collect::<Vec<_>>(),
                );
            }
            println!(
                "{:<12} {:<48} {:<10} ACCOUNTS",
                "APP", "WHAT IT IS", "SIGN-IN"
            );
            for (connector, accounts) in rows {
                println!(
                    "{:<12} {:<48} {:<10} {}",
                    connector.name,
                    connector.description,
                    if connector.signs_in() {
                        "oauth"
                    } else {
                        "token"
                    },
                    if accounts.is_empty() {
                        "-".into()
                    } else {
                        accounts.join(", ")
                    }
                );
            }
            println!(
                "\n{}",
                t!("Every connector needs an account with its service. `starlings connectors connect APP` signs in.")
            );
            0
        }
        "accounts" => {
            let all = take_flag(&mut rest, "--all");
            let app = rest.first().map(String::as_str);
            if let Some(app) = app.filter(|app| connectors::find(app).is_none()) {
                return fail(format!("'{app}' is not a known connector"));
            }
            let rows: Vec<&McpServerConfig> = connectors::accounts(&current, app)
                .filter(|server| all || server.enabled)
                .collect();
            if json {
                return print_json(
                    &rows
                        .iter()
                        .map(|server| {
                            json!({"app": server.connector, "account": server.name,
                                "enabled": server.enabled, "signed_in": signed_in(&context, server)})
                        })
                        .collect::<Vec<_>>(),
                );
            }
            if rows.is_empty() {
                println!(
                    "{}",
                    t!("No connected accounts. `starlings connectors connect APP` adds one.")
                );
            }
            for server in rows {
                println!(
                    "{:<12} {:<24} {}{}",
                    server.connector.as_deref().unwrap_or_default(),
                    server.name,
                    if signed_in(&context, server) {
                        "signed in"
                    } else {
                        "not signed in (connect --reconnect)"
                    },
                    if server.enabled { "" } else { ", disabled" }
                );
            }
            0
        }
        "connect" => {
            let alias = match take_option(&mut rest, "--alias") {
                Ok(alias) => alias,
                Err(error) => return usage(error),
            };
            let reconnect = take_flag(&mut rest, "--reconnect");
            let force = take_flag(&mut rest, "--force");
            let token_stdin = take_flag(&mut rest, "--token-stdin");
            let mode = if take_flag(&mut rest, "--device") {
                SignIn::Device
            } else if take_flag(&mut rest, "--paste") {
                SignIn::Paste
            } else if take_flag(&mut rest, "--no-browser") {
                SignIn::Link
            } else {
                SignIn::Browser
            };
            let connector = match app_of(&rest) {
                Ok(connector) => connector,
                Err(error) => return usage(error),
            };
            let server = if reconnect {
                match connectors::account(&current, connector.name, alias.as_deref()) {
                    Ok(server) => server.clone(),
                    Err(error) => return fail(error),
                }
            } else {
                let name = match connectors::account_name(connector.name, alias.as_deref()) {
                    Ok(name) => name,
                    Err(error) => return fail(error),
                };
                if current.iter().any(|server| server.name == name) {
                    return fail(format!(
                        "'{name}' is already connected; use --reconnect to sign in again, or --alias NAME for another account"
                    ));
                }
                let server = match connector.server(&name) {
                    Ok(server) => server,
                    Err(error) => return fail(error),
                };
                if let Err(error) = context
                    .file()
                    .and_then(|mut file| file.upsert(&server).and_then(|_| file.save()))
                {
                    return fail(error);
                }
                println!(
                    "{}",
                    t!(
                        "Added account '{name}' of {app}.",
                        name = name,
                        app = connector.name
                    )
                );
                server
            };
            if reconnect && !force && signed_in(&context, &server) {
                println!(
                    "{}",
                    t!(
                        "'{name}' is signed in; --force signs in again anyway.",
                        name = server.name
                    )
                );
                return 0;
            }
            match connector.account {
                Account::OAuth => login(&context, &server.name, mode).await,
                Account::Token(variable) => {
                    if !token_stdin {
                        println!(
                            "{}",
                            t!("{app} signs in with a token: create one on the service, then set {variable} for Starlings or run `starlings connectors connect {app} --reconnect --token-stdin` and paste it.", app = connector.name, variable = variable)
                        );
                        return 0;
                    }
                    let mut token = String::new();
                    if std::io::stdin().lock().read_line(&mut token).is_err()
                        || token.trim().is_empty()
                    {
                        return fail("no token on standard input");
                    }
                    match context.store.store(
                        &server.name,
                        &format!("{ENV_KEY_PREFIX}{variable}"),
                        token.trim(),
                    ) {
                        Ok(()) => {
                            println!(
                                "{}",
                                t!("Stored the token of '{name}'.", name = server.name)
                            );
                            0
                        }
                        Err(error) => fail(error),
                    }
                }
            }
        }
        "rename" => {
            let to = match take_option(&mut rest, "--to") {
                Ok(Some(to)) => to,
                Ok(None) => return usage("`rename` needs --to NEW".into()),
                Err(error) => return usage(error),
            };
            let (Some(app), Some(which)) = (rest.first(), rest.get(1)) else {
                return usage("`rename` takes APP and the account's NAME".into());
            };
            let Some(connector) = connectors::find(app) else {
                return fail(format!("'{app}' is not a known connector"));
            };
            let server = match connectors::account(&current, connector.name, Some(which)) {
                Ok(server) => server.clone(),
                Err(error) => return fail(error),
            };
            let alias = to
                .strip_prefix(&format!("{}-", connector.name))
                .unwrap_or(&to);
            let name = match connectors::account_name(connector.name, Some(alias)) {
                Ok(name) => name,
                Err(error) => return fail(error),
            };
            if current.iter().any(|other| other.name == name) {
                return fail(format!("'{name}' exists"));
            }
            let renamed = McpServerConfig {
                name: name.clone(),
                ..server.clone()
            };
            let written = context.file().and_then(|mut file| {
                file.remove(&server.name)?;
                file.upsert(&renamed)?;
                file.save()
            });
            if let Err(error) = written {
                return fail(error);
            }
            let mut keys = vec![OAUTH_KEY.to_string()];
            if let Some(variable) = &server.bearer_token_env {
                keys.push(format!("{ENV_KEY_PREFIX}{variable}"));
            }
            for key in keys {
                if let Ok(Some(value)) = context.store.load(&server.name, &key) {
                    if let Err(error) = context
                        .store
                        .store(&name, &key, &value)
                        .and_then(|()| context.store.delete(&server.name, &key).map(|_| ()))
                    {
                        return fail(error);
                    }
                }
            }
            println!(
                "{}",
                t!(
                    "Renamed '{old}' to '{name}'.",
                    old = server.name,
                    name = name
                )
            );
            0
        }
        "disconnect" | "remove" => {
            let alias = match take_option(&mut rest, "--alias") {
                Ok(alias) => alias,
                Err(error) => return usage(error),
            };
            let yes = take_flag(&mut rest, "--yes") || take_flag(&mut rest, "-y");
            let connector = match app_of(&rest) {
                Ok(connector) => connector,
                Err(error) => return usage(error),
            };
            let server = match connectors::account(&current, connector.name, alias.as_deref()) {
                Ok(server) => server.clone(),
                Err(error) => return fail(error),
            };
            if !yes {
                if !interactive() {
                    return fail("add --yes to disconnect without a terminal");
                }
                if !confirm(
                    &format!("Disconnect '{}' and forget its sign-in?", server.name),
                    false,
                ) {
                    return 1;
                }
            }
            if let Err(error) = context.file().and_then(|mut file| {
                file.remove(&server.name)?;
                file.save()
            }) {
                return fail(error);
            }
            let _ = context.store.delete(&server.name, OAUTH_KEY);
            if let Some(variable) = &server.bearer_token_env {
                let _ = context
                    .store
                    .delete(&server.name, &format!("{ENV_KEY_PREFIX}{variable}"));
            }
            println!("{}", t!("Disconnected '{name}'.", name = server.name));
            0
        }
        other => usage(format!("unknown command `{other}`")),
    }
}
