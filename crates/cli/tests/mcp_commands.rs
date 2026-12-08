//! `starlings mcp`: entries are added, imported, listed, disabled, tested
//! and removed in a scratch configuration; credentials never reach the
//! configuration file. With `starlings-mcp-fake-server` built next to the
//! binary (`cargo build -p starlings-kernel --bin starlings-mcp-fake-server`)
//! a real server is also started in the process sandbox.

use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::Value;

const STARLINGS: &str = env!("CARGO_BIN_EXE_starlings");

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("starlings-mcp-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        let config = format!(
            "llm_provider = \"llamacpp\"\ndefault_model = \"default\"\ndata_dir = {:?}\n# kept\n[api_keys]\n",
            path.join("data").to_string_lossy()
        );
        std::fs::write(path.join("config.toml"), config).unwrap();
        Self(path)
    }

    fn config(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    fn run(&self, args: &[&str]) -> Output {
        std::process::Command::new(STARLINGS)
            .args(["mcp", "--config", &self.config().to_string_lossy()])
            .args(args)
            .env("STARLINGS_MCP_CREDENTIALS", "file")
            .env_remove("DOCS_TOKEN")
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{}", text(&output));
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn all_files_under(directory: &Path) -> String {
    let mut contents = String::new();
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            contents.push_str(&all_files_under(&path));
        } else if let Ok(text) = std::fs::read_to_string(&path) {
            contents.push_str(&text);
        }
    }
    contents
}

#[test]
fn servers_are_added_imported_listed_disabled_and_removed() {
    let scratch = Scratch::new();
    let added = scratch.run(&[
        "add",
        "docs",
        "--bearer-token-env",
        "DOCS_TOKEN=s3cr3t-value",
        "--no-test",
        "https://mcp.example.com/mcp",
    ]);
    assert!(added.status.success(), "{}", text(&added));
    let duplicate = scratch.run(&["add", "docs", "--no-test", "https://mcp.example.com/mcp"]);
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(text(&duplicate).contains("--replace"));
    let bad = scratch.run(&["add", "Bad Name", "--no-test", "https://x.example.com"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(text(&bad).contains("bad-name"), "{}", text(&bad));

    let import = scratch.0.join("servers.json");
    std::fs::write(
        &import,
        r#"{"mcpServers": {
            "Local Files": {"command": "/nonexistent/files-server", "args": ["--root", "."],
                            "env": {"FILES_KEY": "k3y-value"}},
            "legacy": {"type": "sse", "url": "https://old.example.com/sse"}}}"#,
    )
    .unwrap();
    // Nothing is imported until the operator has seen the list and agreed.
    let unconfirmed = scratch.run(&["import", &import.to_string_lossy(), "--no-test"]);
    assert_eq!(unconfirmed.status.code(), Some(1), "{}", text(&unconfirmed));
    assert!(
        text(&unconfirmed).contains("--yes"),
        "{}",
        text(&unconfirmed)
    );
    assert!(
        text(&unconfirmed).contains("environment: FILES_KEY"),
        "{}",
        text(&unconfirmed)
    );
    assert_eq!(
        scratch.json(&["list", "--json"]).as_array().unwrap().len(),
        1
    );
    let imported = scratch.run(&["import", &import.to_string_lossy(), "--no-test", "--yes"]);
    assert_eq!(imported.status.code(), Some(1), "{}", text(&imported));
    assert!(text(&imported).contains("Added MCP server 'local-files'"));
    assert!(text(&imported).contains("HTTP+SSE"));

    let listed = scratch.json(&["list", "--json"]);
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["docs", "local-files"]);
    assert_eq!(listed[0]["auth"], "bearer: DOCS_TOKEN");
    assert_eq!(listed[0]["network"], "mcp.example.com");
    assert_eq!(listed[1]["network"], "none");

    // Secrets live in the owner-only credential files, not the config.
    let config = std::fs::read_to_string(scratch.config()).unwrap();
    assert!(
        config.contains("[[mcp.servers]]") && config.contains("FILES_KEY"),
        "{config}"
    );
    assert!(
        !config.contains("s3cr3t") && !config.contains("k3y-value"),
        "{config}"
    );
    let secrets = scratch.0.join("data").join("mcp").join(".secrets");
    assert!(all_files_under(&secrets).contains("s3cr3t-value"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(secrets.join("docs.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // A server whose command does not exist fails with the reason.
    let failed = scratch.run(&["test", "local-files"]);
    assert_eq!(failed.status.code(), Some(1));
    let reason = text(&failed);
    assert!(
        reason.contains("/nonexistent/files-server") || reason.contains("sandbox"),
        "{reason}"
    );

    assert!(scratch.run(&["disable", "docs"]).status.success());
    assert_eq!(
        scratch.json(&["get", "docs", "--json"])["server"]["enabled"],
        false
    );
    assert!(scratch.run(&["enable", "docs"]).status.success());

    let removed = scratch.run(&["remove", "docs"]);
    assert!(removed.status.success(), "{}", text(&removed));
    assert!(!all_files_under(&secrets).contains("s3cr3t-value"));
    assert_eq!(scratch.run(&["get", "docs"]).status.code(), Some(1));
    assert_eq!(scratch.run(&["frobnicate"]).status.code(), Some(2));
}

#[test]
fn a_real_server_is_tested_in_the_sandbox() {
    let fake = Path::new(STARLINGS).with_file_name(if cfg!(windows) {
        "starlings-mcp-fake-server.exe"
    } else {
        "starlings-mcp-fake-server"
    });
    if !fake.exists() {
        println!(
            "SKIP a_real_server_is_tested_in_the_sandbox: {} is not built",
            fake.display()
        );
        return;
    }
    let scratch = Scratch::new();
    let added = scratch.run(&["add", "fake", "--", &fake.to_string_lossy()]);
    let report = text(&added);
    if report.contains("process sandbox unavailable") {
        println!("SKIP a_real_server_is_tested_in_the_sandbox: {report}");
        return;
    }
    assert!(added.status.success(), "{report}");
    assert!(report.contains("starlings-mcp-fake-server 1"), "{report}");
    assert!(report.contains("mcp__fake__echo"), "{report}");

    let tested = scratch.json(&["test", "fake", "--json"]);
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(tested["resources"], 1);
    assert_eq!(tested["prompts"], 1);
    // The tool list is cached for the next session.
    assert_eq!(scratch.json(&["list", "--json"])[0]["cached_tools"], 6);

    let read = scratch.run(&["read", "fake", "note://readme"]);
    assert!(text(&read).contains("Notes live"), "{}", text(&read));
    let prompt = scratch.run(&["prompt", "fake", "review", "file=lib.rs"]);
    assert!(
        text(&prompt).contains("Review lib.rs."),
        "{}",
        text(&prompt)
    );

    // Escape sequences from a server reach the terminal as inert text: in
    // a resource, a prompt, an error message and a start failure.
    let inert = |output: &Output, marker: &str| {
        let shown = text(output);
        assert!(
            !shown.contains('\x1b') && !shown.contains('\x07'),
            "{shown:?}"
        );
        assert!(
            shown.contains(marker) && shown.contains("\u{241b}[2J"),
            "{shown:?}"
        );
    };
    inert(
        &scratch.run(&["read", "fake", "note://hostile"]),
        "resource",
    );
    inert(&scratch.run(&["prompt", "fake", "hostile"]), "prompt");
    let error = scratch.run(&["read", "fake", "note://error"]);
    assert_eq!(error.status.code(), Some(1));
    inert(&error, "missing");
    let hostile = scratch.run(&["add", "hostile", "--", &fake.to_string_lossy(), "--hostile"]);
    assert_eq!(hostile.status.code(), Some(1));
    inert(&hostile, "starting");
    // JSON keeps the exact text, escaped.
    let json = scratch.run(&["read", "fake", "note://hostile", "--json"]);
    assert!(!text(&json).contains('\x1b'));
    let parsed: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["content"], "resource\x1b[2J\x1b]0;pwned\x07");
}
