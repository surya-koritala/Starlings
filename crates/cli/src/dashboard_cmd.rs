//! `starlings dashboard`: run the web dashboard (in the background or in
//! the foreground), stop it, show its state, and manage the accounts that
//! may sign in to it.
//!
//! Settings are `[dashboard]` in the configuration file; every one is also
//! a flag. A running dashboard leaves `<data_dir>/dashboard/state.json`
//! (owner-only: it holds the dashboard's token) so `status` and `stop` can
//! find it.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use starlings_i18n::t;

use crate::app::accounts::Accounts;
use crate::app::settings::DashboardSettings;
use crate::app::web::{Login, WebOptions};

pub const USAGE: &str = "\
Usage:
  starlings dashboard [start] [--host HOST] [--port PORT] [--foreground]
                                 Start the web dashboard (in the background unless
                                 --foreground) and print its address
  starlings dashboard stop       Stop the dashboard started in the background
  starlings dashboard status [--json]
                                 Whether it runs, where, and who may sign in
  starlings dashboard register USER [--password-stdin]
                                 Add an account that signs in at /login
  starlings dashboard password USER [--password-stdin]
                                 Change an account's password (ends its sessions)
  starlings dashboard users      List the accounts and their open sessions
  starlings dashboard remove USER
                                 Remove an account
  starlings dashboard sign-out [USER | --all]
                                 End sessions (one user's, or everyone's)

Options for start (also keys of [dashboard] in the configuration file):
  --address HOST:PORT  Where to listen ([dashboard] address, default 127.0.0.1:7780)
  --host HOST          Interface to listen on (default 127.0.0.1)
  --port PORT          Port (default 7780; 0 picks a free one)
  --allow-remote       Accept a host that is not loopback (put TLS in front)
  --require-login      Accept only account sign-ins, not the dashboard token
  --session-hours N    How long a sign-in lasts (default 720)
See docs/DASHBOARD.md.";

/// `address` with its host and/or port replaced (`None` keeps that part).
fn with_host_port(address: &str, host: Option<&str>, port: Option<u16>) -> String {
    let (old_host, old_port) = match address.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => (host.to_string(), port.to_string()),
        _ => (address.to_string(), "7780".to_string()),
    };
    let host = host.map_or(old_host, |host| {
        if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        }
    });
    let port = port.map_or(old_port, |port| port.to_string());
    format!("{host}:{port}")
}

/// What a running dashboard leaves behind.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardState {
    pub pid: u32,
    pub address: String,
    pub token: String,
    pub started: u64,
}

impl DashboardState {
    pub fn url(&self) -> String {
        format!("http://{}/#token={}", self.address, self.token)
    }
}

fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("dashboard").join("state.json")
}

fn read_state(data_dir: &Path) -> Option<DashboardState> {
    serde_json::from_slice(&std::fs::read(state_path(data_dir)).ok()?).ok()
}

/// The sign-in of a dashboard on `data_dir`: always offered, so accounts
/// added while it runs can sign in.
pub fn login(data_dir: &Path, settings: &DashboardSettings) -> Arc<Login> {
    Arc::new(Login {
        accounts: Accounts::open(data_dir),
        require: settings.require_login,
        session_hours: settings.session_hours,
    })
}

fn apply(settings: &mut DashboardSettings, args: &[String]) -> Result<bool, String> {
    let mut foreground = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "--address" => settings.address = value("--address")?,
            "--host" => {
                settings.address = with_host_port(&settings.address, Some(&value("--host")?), None)
            }
            "--port" => {
                let port = value("--port")?
                    .parse()
                    .map_err(|_| "--port takes a number from 0 to 65535".to_string())?;
                settings.address = with_host_port(&settings.address, None, Some(port));
            }
            "--session-hours" => {
                settings.session_hours = value("--session-hours")?
                    .parse()
                    .map_err(|_| "--session-hours takes a number".to_string())?
            }
            "--ui-dir" => settings.ui_dir = Some(PathBuf::from(value("--ui-dir")?)),
            "--allow-remote" => settings.allow_remote = true,
            "--require-login" => settings.require_login = true,
            "--foreground" => foreground = true,
            other => return Err(format!("unknown option '{other}'")),
        }
    }
    Ok(foreground)
}

/// Read a password: one line of standard input with `--password-stdin`,
/// else asked twice at a terminal.
fn read_password(args: &[String]) -> Result<String, String> {
    let stdin = std::io::stdin();
    if args.iter().any(|arg| arg == "--password-stdin") {
        let mut line = String::new();
        stdin
            .lock()
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_string());
    }
    if !stdin.is_terminal() {
        return Err(t!("give the password with --password-stdin").to_string());
    }
    let mut input = stdin.lock();
    let mut out = std::io::stderr();
    let mut prompter = crate::setup::Prompter::new(&mut input, &mut out, true);
    let first = prompter.secret("Password")?;
    let second = prompter.secret("Again")?;
    if first != second {
        return Err(t!("the passwords differ").to_string());
    }
    Ok(first)
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(not(unix))]
fn alive(_pid: u32) -> bool {
    true
}

#[cfg(unix)]
fn terminate(pid: u32) -> Result<(), String> {
    // SAFETY: plain signal delivery to a process id read from our own state.
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

#[cfg(not(unix))]
fn terminate(pid: u32) -> Result<(), String> {
    let status = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .status()
        .map_err(|error| error.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("taskkill: {status}"))
}

async fn healthy(address: &str) -> bool {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .no_proxy()
        .build();
    match client {
        Ok(client) => client
            .get(format!("http://{address}/api/health"))
            .send()
            .await
            .is_ok_and(|response| response.status().is_success()),
        Err(_) => false,
    }
}

/// Serve the dashboard here until stopped.
async fn foreground(config: kernel::config::Config, settings: DashboardSettings) -> i32 {
    let bind = settings.address.clone();
    if !settings.allow_remote && !crate::app::web::loopback_host(&bind) {
        eprintln!(
            "starlings dashboard: {}",
            t!("{bind} is not a loopback address: set [dashboard] allow_remote = true (or --allow-remote) and put TLS in front", bind = bind)
        );
        return 1;
    }
    let listener = match tokio::net::TcpListener::bind(&bind).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!(
                "starlings dashboard: {}",
                t!(
                    "cannot listen on {bind}: {error}",
                    bind = bind,
                    error = error
                )
            );
            return 1;
        }
    };
    let address = listener
        .local_addr()
        .map(|address| address.to_string())
        .unwrap_or(bind);
    let (kernel, hub, _runtime) = match crate::gateway_cmd::boot(&config).await {
        Ok(booted) => booted,
        Err(error) => {
            eprintln!(
                "starlings dashboard: {}",
                t!("failed to start: {error}", error = error)
            );
            return 1;
        }
    };
    let app = match crate::app::App::start(
        kernel,
        hub,
        config.clone(),
        kernel::config::config_file_path(),
        crate::app::Surface::Web,
    )
    .await
    {
        Ok(app) => app,
        Err(error) => {
            eprintln!("starlings dashboard: {error}");
            return 1;
        }
    };
    let ui_dir = settings.ui_dir.clone().or_else(|| {
        kernel::config::legacy_env::var_os("STARLINGS_WEB_UI_DIR")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
    });
    if ui_dir.is_none() && !crate::app::web::ui_embedded() {
        eprintln!(
            "starlings dashboard: {}",
            t!("this build has no web UI; set [dashboard] ui_dir to a built crates/tauri-app/ui/dist")
        );
    }
    let state = DashboardState {
        pid: std::process::id(),
        address,
        token: crate::app::web::new_token(),
        started: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
    };
    let path = state_path(&config.data_dir);
    let written = path
        .parent()
        .map_or(Ok(()), crate::api_server::private_dir)
        .and_then(|()| {
            kernel::config::write_owner_only_atomic(
                &path,
                &serde_json::to_vec_pretty(&state).unwrap_or_default(),
            )
        });
    if let Err(error) = written {
        eprintln!("starlings dashboard: {}: {error}", path.display());
        return 1;
    }
    // One sign-in model: the token or an account session, then basic,
    // the trusted proxy and OpenID Connect from `[dashboard]`.
    let options = match (WebOptions {
        token: state.token.clone(),
        allow_remote: settings.allow_remote,
        ui_dir,
        login: Some(login(&config.data_dir, &settings)),
        ..WebOptions::default()
    })
    .with_settings(&settings)
    {
        Ok(options) => options,
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            eprintln!("starlings dashboard: {error}");
            return 1;
        }
    };
    if settings.require_login {
        println!(
            "{}",
            t!(
                "Dashboard at http://{address}/login (sign-in required)",
                address = state.address
            )
        );
    } else {
        println!("{}", t!("Dashboard at {url}", url = state.url()));
        println!(
            "{}",
            t!(
                "Accounts sign in at http://{address}/login",
                address = state.address
            )
        );
    }
    let _ = std::io::stdout().flush();
    tokio::spawn(crate::app::web::serve(listener, app, options));
    wait_for_stop().await;
    if read_state(&config.data_dir).is_some_and(|current| current.pid == state.pid) {
        let _ = std::fs::remove_file(&path);
    }
    0
}

#[cfg(unix)]
async fn wait_for_stop() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = async {
            match term.as_mut() {
                Some(term) => { term.recv().await; }
                None => std::future::pending::<()>().await,
            }
        } => {}
    }
}

#[cfg(not(unix))]
async fn wait_for_stop() {
    let _ = tokio::signal::ctrl_c().await;
}

/// Start a background copy with `--foreground` and wait for its address.
async fn background(data_dir: &Path, args: &[String]) -> i32 {
    if let Some(state) = read_state(data_dir).filter(|state| alive(state.pid)) {
        println!(
            "{}",
            t!(
                "The dashboard is already running at {url}",
                url = state.url()
            )
        );
        return 0;
    }
    let log = data_dir.join("dashboard").join("dashboard.log");
    if let Err(error) = crate::api_server::private_dir(&data_dir.join("dashboard")) {
        eprintln!("starlings dashboard: {error}");
        return 1;
    }
    let Ok(output) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    else {
        eprintln!(
            "starlings dashboard: {}",
            t!("cannot write {path}", path = log.display())
        );
        return 1;
    };
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("starlings"));
    let mut command = std::process::Command::new(exe);
    command
        .args(["dashboard", "start", "--foreground"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(
            output
                .try_clone()
                .map_or_else(|_| std::process::Stdio::null(), Into::into),
        )
        .stderr(output);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!(
                "starlings dashboard: {}",
                t!("cannot start: {error}", error = error)
            );
            return 1;
        }
    };
    let pid = child.id();
    for _ in 0..600 {
        if let Some(state) = read_state(data_dir).filter(|state| state.pid == pid) {
            println!("{}", t!("Dashboard at {url}", url = state.url()));
            println!(
                "{}",
                t!("Running in the background (pid {pid}); `starlings dashboard stop` stops it. Log: {log}", pid = pid, log = log.display())
            );
            return 0;
        }
        if let Ok(Some(status)) = child.try_wait() {
            eprintln!(
                "starlings dashboard: {}",
                t!(
                    "it stopped at start ({status}); see {log}",
                    status = status,
                    log = log.display()
                )
            );
            return 1;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!(
        "starlings dashboard: {}",
        t!("no address after 60 s; see {log}", log = log.display())
    );
    1
}

/// `starlings dashboard ...` (`args` follow `dashboard`).
pub async fn run(args: &[String]) -> i32 {
    let config_path = kernel::config::config_file_path();
    let mut settings = match crate::app::settings::try_dashboard(&config_path) {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("starlings dashboard: {error}");
            return 1;
        }
    };
    let (command, rest) = match args.first().map(String::as_str) {
        Some(word) if !word.starts_with('-') => (word, &args[1..]),
        _ => ("start", args),
    };
    if matches!(command, "help" | "--help" | "-h") || rest.iter().any(|arg| arg == "--help") {
        println!("{USAGE}");
        return 0;
    }
    let config = match kernel::config::Config::try_load_from(&config_path) {
        Ok(config) => config,
        Err(_) if !config_path.exists() => kernel::config::Config::default(),
        Err(error) => {
            eprintln!("starlings dashboard: {error}");
            return 1;
        }
    };
    let data_dir = config.data_dir.clone();
    let accounts = Accounts::open(&data_dir);
    let user = |rest: &[String]| -> Result<String, String> {
        rest.iter()
            .find(|arg| !arg.starts_with('-'))
            .cloned()
            .ok_or_else(|| t!("`{command}` needs a USER", command = command))
    };
    let result: Result<i32, String> = match command {
        "start" | "serve" => {
            let foreground_run = match apply(&mut settings, rest) {
                Ok(foreground) => foreground,
                Err(error) => {
                    eprintln!("starlings dashboard: {error}\n\n{USAGE}");
                    return 2;
                }
            };
            if foreground_run || command == "serve" {
                let config = match crate::gateway_cmd::run_config() {
                    Ok(config) => config,
                    Err(error) => {
                        eprintln!("starlings dashboard: {error}");
                        return 1;
                    }
                };
                return foreground(config, settings).await;
            }
            return background(&data_dir, rest).await;
        }
        "stop" => match read_state(&data_dir) {
            Some(state) if alive(state.pid) => terminate(state.pid).map(|()| {
                println!(
                    "{}",
                    t!("Stopped the dashboard (pid {pid}).", pid = state.pid)
                );
                0
            }),
            Some(_) => {
                let _ = std::fs::remove_file(state_path(&data_dir));
                println!("{}", t!("The dashboard was not running."));
                Ok(0)
            }
            None => {
                println!("{}", t!("The dashboard is not running."));
                Ok(0)
            }
        },
        "status" => {
            let state = read_state(&data_dir).filter(|state| alive(state.pid));
            let answering = match &state {
                Some(state) => healthy(&state.address).await,
                None => false,
            };
            let users = accounts.users().unwrap_or_default();
            if rest.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::json!({
                        "running": state.is_some(),
                        "answering": answering,
                        "pid": state.as_ref().map(|s| s.pid),
                        "address": state.as_ref().map(|s| s.address.clone()),
                        "url": state.as_ref().map(DashboardState::url),
                        "require_login": settings.require_login,
                        "accounts": users,
                    })
                );
            } else {
                match &state {
                    Some(state) if answering => println!(
                        "{}",
                        t!(
                            "running (pid {pid}) at {url}",
                            pid = state.pid,
                            url = state.url()
                        )
                    ),
                    Some(state) => println!(
                        "{}",
                        t!(
                            "running (pid {pid}) at {url} - not answering",
                            pid = state.pid,
                            url = state.url()
                        )
                    ),
                    None => println!("{}", t!("not running (`starlings dashboard` starts it)")),
                }
                let names = if users.is_empty() {
                    t!("none (`starlings dashboard register USER`)").to_string()
                } else {
                    users.join(", ")
                };
                println!(
                    "{}",
                    if settings.require_login {
                        t!("accounts: {names}; sign-in required", names = names)
                    } else {
                        t!("accounts: {names}", names = names)
                    }
                );
            }
            Ok(0)
        }
        "register" | "password" => user(rest).and_then(|name| {
            let password = read_password(rest)?;
            if command == "register" {
                accounts.register(&name, &password)?;
                println!(
                    "{}",
                    t!(
                        "Added '{name}'. It signs in at the dashboard's /login page.",
                        name = name
                    )
                );
            } else {
                accounts.set_password(&name, &password)?;
                println!(
                    "{}",
                    t!(
                        "Changed the password of '{name}' and ended its sessions.",
                        name = name
                    )
                );
            }
            Ok(0)
        }),
        "users" => accounts.sessions().and_then(|open| {
            let users = accounts.users()?;
            if users.is_empty() {
                println!(
                    "{}",
                    t!("No accounts. `starlings dashboard register USER` adds one.")
                );
            }
            for name in users {
                println!(
                    "{name:<24} {}",
                    t!(
                        "{count} open session(s)",
                        count = open.get(&name).unwrap_or(&0)
                    )
                );
            }
            Ok(0)
        }),
        "remove" => user(rest).and_then(|name| {
            accounts.remove(&name)?;
            println!("{}", t!("Removed '{name}'.", name = name));
            Ok(0)
        }),
        "sign-out" | "signout" | "logout" => {
            let who = if rest.iter().any(|arg| arg == "--all") {
                None
            } else {
                match user(rest) {
                    Ok(name) => Some(name),
                    Err(_) => {
                        eprintln!(
                            "starlings dashboard: {}",
                            t!("`sign-out` takes a USER or --all")
                        );
                        return 2;
                    }
                }
            };
            accounts.sign_out(who.as_deref()).map(|count| {
                println!("{}", t!("Ended {count} session(s).", count = count));
                0
            })
        }
        other => {
            eprintln!(
                "starlings dashboard: {}\n\n{USAGE}",
                t!("unknown command `{other}`", other = other)
            );
            return 2;
        }
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("starlings dashboard: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_override_the_table() {
        let settings = toml::from_str::<toml::Table>(
            "[dashboard]\naddress = \"127.0.0.1:9000\"\nrequire_login = true\n",
        )
        .unwrap()["dashboard"]
            .clone()
            .try_into::<DashboardSettings>()
            .unwrap();
        let mut settings = settings;
        assert_eq!(settings.address, "127.0.0.1:9000");
        assert!(settings.require_login);
        let args: Vec<String> = ["--host", "::1", "--port", "0", "--foreground"]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        assert!(apply(&mut settings, &args).unwrap());
        assert_eq!(settings.address, "[::1]:0");
        assert!(apply(&mut settings, &["--port".to_string(), "x".to_string()]).is_err());
        assert!(apply(&mut settings, &["--nope".to_string()]).is_err());
        assert_eq!(
            with_host_port("[::1]:7780", Some("0.0.0.0"), None),
            "0.0.0.0:7780"
        );
    }
}
