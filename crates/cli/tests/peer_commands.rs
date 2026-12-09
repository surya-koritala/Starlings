//! `starlings peer add|list|remove|send` against a scripted A2A peer.

use std::process::{Command, Output, Stdio};

use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn starlings(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_starlings"))
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_DATA_HOME", home)
        .env("STARLINGS_CONFIG", home.join("config.toml"))
        .env("LAB_TOKEN", "secret-token")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[tokio::test]
async fn peers_are_added_listed_messaged_and_removed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/agent-card.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "Lab"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/platforms/a2a/"))
        .and(header("authorization", "Bearer secret-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"task": {"contextId": "ctx-1",
                "artifacts": [{"parts": [{"kind": "text", "text": "all green"}]}]}}})))
        .mount(&server)
        .await;
    let home = tempfile::tempdir().unwrap();
    let home = home.path().to_path_buf();
    let uri = server.uri();
    let run = move |args: Vec<String>| {
        let home = home.clone();
        tokio::task::spawn_blocking(move || {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            starlings(&home, &args)
        })
    };
    let added = run(vec![
        "peer".into(),
        "add".into(),
        "lab".into(),
        uri.clone(),
        "--token-env".into(),
        "LAB_TOKEN".into(),
    ])
    .await
    .unwrap();
    assert!(added.status.success(), "{}", text(&added));
    assert!(
        text(&added).contains("answers as \"Lab\""),
        "{}",
        text(&added)
    );

    let listed = run(vec!["peer".into(), "list".into(), "--json".into()])
        .await
        .unwrap();
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed[0]["name"], "lab");
    assert_eq!(listed[0]["token"], "environment");

    let sent = run(vec![
        "peer".into(),
        "send".into(),
        "lab".into(),
        "status".into(),
        "please".into(),
    ])
    .await
    .unwrap();
    assert!(sent.status.success(), "{}", text(&sent));
    assert_eq!(String::from_utf8_lossy(&sent.stdout).trim(), "all green");
    assert!(text(&sent).contains("--context ctx-1"));

    let removed = run(vec!["peer".into(), "remove".into(), "lab".into()])
        .await
        .unwrap();
    assert!(removed.status.success());
    let missing = run(vec!["peer".into(), "send".into(), "lab".into(), "x".into()])
        .await
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(text(&missing).contains("no peer 'lab'"));
}
