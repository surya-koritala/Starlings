//! `starlings connectors`: the catalog, and a token account connected,
//! renamed and disconnected in a scratch configuration.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn run(dir: &std::path::Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_starlings"))
        .arg("connectors")
        .args(["--config", &dir.join("config.toml").to_string_lossy()])
        .args(args)
        .env("STARLINGS_MCP_CREDENTIALS", "file")
        .env_remove("GITHUB_PERSONAL_ACCESS_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        input.write_all(text.as_bytes()).unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn a_token_account_is_connected_renamed_and_disconnected() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    std::fs::write(
        dir.join("config.toml"),
        format!(
            "llm_provider = \"llamacpp\"\ndefault_model = \"default\"\ndata_dir = {:?}\n[api_keys]\n",
            dir.join("data").to_string_lossy()
        ),
    )
    .unwrap();
    let json = |args: &[&str]| -> Value {
        let output = run(dir, args, None);
        assert!(output.status.success(), "{}", text(&output));
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let catalog = json(&["list", "--json"]);
    let linear = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["app"] == "linear")
        .unwrap();
    assert_eq!(linear["sign_in"], "OAuth in the browser");
    assert_eq!(linear["needs_account"], true);
    assert!(text(&run(dir, &["list"], None)).contains("notion"));

    let connected = run(
        dir,
        &["connect", "github", "--alias", "work", "--token-stdin"],
        Some("ghp_example\n"),
    );
    assert!(connected.status.success(), "{}", text(&connected));
    let config = std::fs::read_to_string(dir.join("config.toml")).unwrap();
    assert!(config.contains("connector = \"github\""), "{config}");
    assert!(!config.contains("ghp_example"), "{config}");
    let again = run(dir, &["connect", "github", "--alias", "work"], None);
    assert_eq!(again.status.code(), Some(1), "{}", text(&again));
    let accounts = json(&["accounts", "--json"]);
    assert_eq!(accounts[0]["account"], "github-work");
    assert_eq!(accounts[0]["signed_in"], true);

    let renamed = run(dir, &["rename", "github", "work", "--to", "job"], None);
    assert!(renamed.status.success(), "{}", text(&renamed));
    let accounts = json(&["accounts", "github", "--json"]);
    assert_eq!(accounts[0]["account"], "github-job");
    assert_eq!(accounts[0]["signed_in"], true, "the token moved with it");

    let refused = run(dir, &["disconnect", "github"], None);
    assert_eq!(refused.status.code(), Some(1), "no terminal and no --yes");
    let gone = run(dir, &["disconnect", "github", "--yes"], None);
    assert!(gone.status.success(), "{}", text(&gone));
    assert!(json(&["accounts", "--json"]).as_array().unwrap().is_empty());
    assert_eq!(run(dir, &["connect", "nope"], None).status.code(), Some(2));
    assert_eq!(run(dir, &["bogus"], None).status.code(), Some(2));
}
