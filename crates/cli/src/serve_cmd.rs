//! `starlings serve`: the HTTP API server (OpenAI-compatible routes,
//! sessions and jobs) on a booted kernel and conversation hub.

use std::sync::Arc;
use std::time::Duration;

use kernel::config::Config;

use crate::api_server::{is_loopback_bind, ApiServer, ApiSettings};
use crate::gateway_cmd::{boot, gateway_for, run_config};

pub const SERVE_USAGE: &str = "\
Usage:
  starlings serve [OPTIONS]      Serve the HTTP API until stopped
  starlings serve key            Print the API key (one is generated on first use)

Options:
  --bind ADDR          Address to listen on (default 127.0.0.1:7790)
  --allow-remote       Accept an address that is not loopback (put TLS in front)
  --no-jobs            Do not run scheduled jobs in this process
  --model-name NAME    The model name the API answers to (default starlings)

The API speaks the OpenAI shapes: point a client at http://ADDR/v1 with the key as
its API key. Routes: /v1/chat/completions, /v1/responses, /v1/models, /api/sessions,
/api/jobs. Every option is also a key of [api_server] in the configuration file.
See docs/API_SERVER.md.";

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings serve: {message}");
    1
}

/// Apply command-line options to `settings`. `Ok(false)` after `--help`.
fn apply_options(settings: &mut ApiSettings, args: &[String]) -> Result<bool, String> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "--bind" => settings.bind = value("--bind")?,
            "--model-name" => settings.model_name = value("--model-name")?,
            "--allow-remote" => settings.allow_remote = true,
            "--no-jobs" => settings.jobs = false,
            "-h" | "--help" | "help" => return Ok(false),
            other => return Err(format!("unknown option '{other}'")),
        }
    }
    Ok(true)
}

/// Bind and serve the API on an already booted kernel. Returns the server
/// and the address it listens on; the caller keeps the process alive.
pub async fn start(
    kernel: Arc<kernel::AgentKernelImpl>,
    hub: harness_server::ConversationHub,
    config: &Config,
    config_path: std::path::PathBuf,
    settings: ApiSettings,
    gateway: Option<Arc<gateway::Gateway>>,
) -> Result<(Arc<ApiServer>, std::net::SocketAddr), String> {
    if !settings.allow_remote && !is_loopback_bind(&settings.bind) {
        return Err(format!(
            "{} is not a loopback address: set [api_server] allow_remote = true (or --allow-remote) and put TLS in front",
            settings.bind
        ));
    }
    let listener = tokio::net::TcpListener::bind(&settings.bind)
        .await
        .map_err(|error| format!("cannot listen on {}: {error}", settings.bind))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    let server = ApiServer::new(kernel, hub, config.clone(), config_path, settings, gateway)?;
    tokio::spawn(Arc::clone(&server).serve(listener));
    Ok((server, address))
}

/// Say where the API is and how to call it.
pub fn announce(server: &ApiServer, address: std::net::SocketAddr) {
    eprintln!("starlings: API server at http://{address}/v1");
    if server.key_generated() {
        eprintln!(
            "starlings: generated API key (shown once; `starlings serve key` prints it again): {}",
            server.key()
        );
    }
}

/// `starlings serve …`.
pub async fn run(args: &[String]) -> i32 {
    let mut settings = match ApiSettings::load(&kernel::config::config_file_path()) {
        Ok(settings) => settings,
        Err(error) => return fail(error),
    };
    let print_key = args.first().map(String::as_str) == Some("key");
    match apply_options(&mut settings, if print_key { &args[1..] } else { args }) {
        Ok(true) => {}
        Ok(false) => {
            println!("{SERVE_USAGE}");
            return 0;
        }
        Err(error) => {
            eprintln!("starlings serve: {error}\n\n{SERVE_USAGE}");
            return 2;
        }
    }
    let config = match run_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let (kernel, hub, _runtime) = match boot(&config).await {
        Ok(booted) => booted,
        Err(error) => return fail(format!("failed to start: {error}")),
    };
    if print_key {
        return match ApiServer::new(
            kernel,
            hub,
            config.clone(),
            kernel::config::config_file_path(),
            settings,
            None,
        ) {
            Ok(server) => {
                println!("{}", server.key());
                0
            }
            Err(error) => fail(error),
        };
    }
    // The gateway object runs jobs; its chat platforms are not started here.
    let gateway = match gateway_for(&config, Arc::clone(&kernel), hub.clone()).await {
        Ok((gateway, _)) => Some(gateway),
        Err(error) => {
            eprintln!("starlings serve: jobs are off: {error}");
            None
        }
    };
    let run_jobs = settings.jobs;
    let (server, address) = match start(
        kernel,
        hub,
        &config,
        kernel::config::config_file_path(),
        settings,
        gateway.clone(),
    )
    .await
    {
        Ok(started) => started,
        Err(error) => return fail(error),
    };
    announce(&server, address);
    eprintln!(
        "starlings: model {}, profile {}. Ctrl-C stops.",
        crate::commands::configured_model(&config),
        kernel::config::active_profile()
    );
    let scheduler = gateway
        .filter(|_| run_jobs)
        .map(|gateway| tokio::spawn(async move { gateway.schedule(Duration::from_secs(1)).await }));
    let _ = tokio::signal::ctrl_c().await;
    if let Some(scheduler) = scheduler {
        scheduler.abort();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_override_the_configuration() {
        let mut settings = ApiSettings::default();
        let args: Vec<String> = [
            "--bind",
            "127.0.0.1:0",
            "--no-jobs",
            "--model-name",
            "agent",
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
        assert!(apply_options(&mut settings, &args).unwrap());
        assert_eq!(settings.bind, "127.0.0.1:0");
        assert_eq!(settings.model_name, "agent");
        assert!(!settings.jobs);
        assert!(!apply_options(&mut settings, &["--help".to_string()]).unwrap());
        assert!(apply_options(&mut settings, &["--bind".to_string()]).is_err());
        assert!(apply_options(&mut settings, &["--nope".to_string()]).is_err());
    }
}
