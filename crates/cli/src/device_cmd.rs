//! `starlings device serve`: let an agent hosted elsewhere run commands on
//! this computer (`[sandbox] isolation = "device"` on the agent's side).

use std::path::PathBuf;

use kernel::run_backend::gateway::{serve, ServeOptions};

const USAGE: &str = "\
starlings device serve [--listen ADDR] [--dir PATH] [--token-env NAME] [--shell PATH]

Serves the exec gateway protocol so an agent configured with
[sandbox] isolation = \"device\" runs its commands on this computer, as you,
in --dir (default: the current directory). Every request must carry the
token in the environment variable --token-env (default STARLINGS_DEVICE_TOKEN);
without one, a token is made and printed. --listen defaults to 127.0.0.1:7878:
reach it through an SSH tunnel or a private network.";

/// Run `starlings device ARGS`; returns the exit status.
pub async fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("serve") => {}
        Some("-h" | "--help" | "help") | None => {
            println!("{USAGE}");
            return 0;
        }
        Some(other) => {
            eprintln!("starlings device: unknown command '{other}'\n\n{USAGE}");
            return 2;
        }
    }
    let mut listen = "127.0.0.1:7878".to_string();
    let mut directory = None;
    let mut token_env = "STARLINGS_DEVICE_TOKEN".to_string();
    let mut shell = PathBuf::from("/bin/sh");
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        let Some(value) = rest.next() else {
            eprintln!("starlings device serve: {flag} needs a value\n\n{USAGE}");
            return 2;
        };
        match flag.as_str() {
            "--listen" => listen = value.clone(),
            "--dir" => directory = Some(PathBuf::from(value)),
            "--token-env" => token_env = value.clone(),
            "--shell" => shell = PathBuf::from(value),
            _ => {
                eprintln!("starlings device serve: unknown option '{flag}'\n\n{USAGE}");
                return 2;
            }
        }
    }
    let directory = match directory.map_or_else(std::env::current_dir, std::fs::canonicalize) {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("starlings device serve: {error}");
            return 1;
        }
    };
    let token = match std::env::var(&token_env).ok().filter(|t| !t.is_empty()) {
        Some(token) => token,
        None => {
            let token = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            eprintln!("No ${token_env}: this run's token is {token}");
            token
        }
    };
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("starlings device serve: cannot listen on {listen}: {error}");
            return 1;
        }
    };
    eprintln!(
        "Serving commands in {} on {listen}; Ctrl-C stops.",
        directory.display()
    );
    serve(
        listener,
        ServeOptions {
            token,
            directory,
            shell,
        },
    )
    .await;
    1
}
