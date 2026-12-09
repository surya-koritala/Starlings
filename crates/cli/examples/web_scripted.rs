//! The web dashboard on a scripted model, for the browser smoke test
//! (`crates/tauri-app/ui/tests/web`). Nothing here reaches a network.
//!
//! `cargo run -p starlings-cli --example web_scripted -- PORT TOKEN`
//! serves the UI from `STARLINGS_WEB_UI_DIR` (or the embedded build).

#[path = "../tests/support/mod.rs"]
mod support;

use std::sync::Arc;

use serde_json::json;
use starlings_cli::app::web::{serve, WebOptions};
use starlings_cli::app::{App, Surface};
use support::{Reply, Rig, PROVIDER};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let port = args.next().unwrap_or_else(|| "4180".into());
    let token = args
        .next()
        .unwrap_or_else(|| "smoke-token-0123456789".into());
    let rig = Rig::with_profile("elevated", |call| {
        if call.prompt.contains("delete") && call.tool_results.is_empty() {
            return Reply::Tool("delete_file", json!({"path": "victim.txt"}));
        }
        if !call.tool_results.is_empty() {
            return Reply::Text("The file is handled.".into());
        }
        let words: Vec<String> = format!("You said: {}", call.prompt)
            .split_inclusive(' ')
            .map(str::to_string)
            .collect();
        Reply::Stream {
            first: std::time::Duration::from_millis(20),
            chunks: words,
            gap: std::time::Duration::from_millis(5),
        }
    })
    .await;
    let config = kernel::config::Config {
        data_dir: rig.data_dir.clone(),
        llm_provider: PROVIDER.into(),
        default_model: "scripted-model".into(),
        permission_profile: "elevated".into(),
        setup_complete: true,
        ..kernel::config::Config::default()
    };
    // The pages edit this file and reload it; it starts as the running
    // configuration, so an edit does not lose the provider.
    std::fs::write(
        rig.data_dir.join("config.toml"),
        toml::to_string(&config).expect("configuration as TOML"),
    )
    .expect("write the configuration");
    let app = App::start(
        Arc::clone(&rig.kernel),
        rig.hub.clone(),
        config,
        rig.data_dir.join("config.toml"),
        Surface::Web,
    )
    .await
    .expect("backend");
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .expect("bind");
    eprintln!("web_scripted: http://127.0.0.1:{port}/#token={token}");
    serve(
        listener,
        app,
        WebOptions {
            token,
            ui_dir: std::env::var_os("STARLINGS_WEB_UI_DIR").map(Into::into),
            ..WebOptions::default()
        },
    )
    .await;
    drop(rig);
}
