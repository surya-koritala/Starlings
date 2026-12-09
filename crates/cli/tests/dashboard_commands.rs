//! `starlings dashboard`: accounts, and a background start, status and stop.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn starlings(home: &std::path::Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_starlings"))
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_DATA_HOME", home)
        .env("STARLINGS_CONFIG", home.join("config.toml"))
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
fn accounts_are_registered_listed_signed_out_and_the_dashboard_starts_and_stops() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "llm_provider = \"llamacpp\"\ndefault_model = \"default\"\ndata_dir = {:?}\n\n[dashboard]\naddress = \"127.0.0.1:0\"\n\n[api_keys]\n",
            home.join("data").to_string_lossy()
        ),
    )
    .unwrap();
    let run = |args: &[&str], stdin: Option<&str>| starlings(home, args, stdin);

    let added = run(
        &["dashboard", "register", "ada", "--password-stdin"],
        Some("correct horse\n"),
    );
    assert!(added.status.success(), "{}", text(&added));
    let again = run(
        &["dashboard", "register", "ada", "--password-stdin"],
        Some("correct horse\n"),
    );
    assert_eq!(again.status.code(), Some(1), "{}", text(&again));
    let short = run(
        &["dashboard", "register", "bob", "--password-stdin"],
        Some("short\n"),
    );
    assert_eq!(short.status.code(), Some(1));
    let users = run(&["dashboard", "users"], None);
    assert!(text(&users).contains("ada"), "{}", text(&users));
    let changed = run(
        &["dashboard", "password", "ada", "--password-stdin"],
        Some("battery staple\n"),
    );
    assert!(changed.status.success(), "{}", text(&changed));
    assert!(run(&["dashboard", "sign-out", "--all"], None)
        .status
        .success());

    let status: Value =
        serde_json::from_slice(&run(&["dashboard", "status", "--json"], None).stdout).unwrap();
    assert_eq!(status["running"], false);
    assert_eq!(status["accounts"][0], "ada");

    let started = run(&["dashboard", "start"], None);
    assert!(started.status.success(), "{}", text(&started));
    assert!(text(&started).contains("#token="), "{}", text(&started));
    let status: Value =
        serde_json::from_slice(&run(&["dashboard", "status", "--json"], None).stdout).unwrap();
    assert_eq!(status["running"], true, "{status}");
    assert_eq!(status["answering"], true, "{status}");
    let stopped = run(&["dashboard", "stop"], None);
    assert!(stopped.status.success(), "{}", text(&stopped));
    let mut gone = false;
    for _ in 0..100 {
        let status: Value =
            serde_json::from_slice(&run(&["dashboard", "status", "--json"], None).stdout).unwrap();
        if status["running"] == false {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(gone, "the dashboard did not stop");
    assert!(run(&["dashboard", "remove", "ada"], None).status.success());
    assert_eq!(run(&["dashboard", "bogus"], None).status.code(), Some(2));
}
