//! `starlings pause` / `unpause`: one switch in the data directory stops
//! every turn and tool call until it is released.

use std::path::Path;
use std::process::{Command, Output};

fn starlings(root: &Path, arguments: &[&str]) -> Output {
    let config = root.join("config.toml");
    if !config.exists() {
        std::fs::write(
            &config,
            format!(
                "llm_provider = \"openai-compatible\"\ndefault_model = \"fixture-model\"\ndata_dir = {:?}\n[api_keys]\nopenai-compatible = \"k\"\n[provider]\nbase_url = \"http://127.0.0.1:9\"\n",
                root.join("data").to_string_lossy()
            ),
        )
        .unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_starlings"))
        .args(arguments)
        .env("HOME", root.join("home"))
        .env("STARLINGS_CONFIG", &config)
        .output()
        .expect("run starlings")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_paused_installation_starts_no_turn_until_resumed() {
    let root = tempfile::tempdir().unwrap();
    let status = starlings(root.path(), &["pause", "--status"]);
    assert!(stdout(&status).contains("No emergency stop"), "{status:?}");

    let paused = starlings(root.path(), &["pause", "--reason", "runaway job"]);
    assert!(paused.status.success(), "{paused:?}");
    assert!(stdout(&paused).contains("runaway job"));
    assert!(root.path().join("data/emergency-stop.json").exists());
    assert!(stdout(&starlings(root.path(), &["pause", "--status"])).contains("engaged by cli"));

    let turn = starlings(root.path(), &["-c", "say hello"]);
    let said = format!("{}{}", stdout(&turn), String::from_utf8_lossy(&turn.stderr));
    assert!(!turn.status.success(), "{said}");
    assert!(said.contains("emergency stop engaged"), "{said}");

    let resumed = starlings(root.path(), &["unpause"]);
    assert!(stdout(&resumed).contains("released"), "{resumed:?}");
    assert!(!root.path().join("data/emergency-stop.json").exists());
    assert!(stdout(&starlings(root.path(), &["unpause"])).contains("No emergency stop was engaged"));
}
