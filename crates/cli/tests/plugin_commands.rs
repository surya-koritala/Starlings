//! `starlings plugin ...` end to end, offline: the binary against a private
//! home, the repository's example plugins and the bundled ones.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins")
}

fn starlings(home: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_starlings"))
        .args(arguments)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("STARLINGS_CONFIG", home.join("config.toml"))
        .env("STARLINGS_PLUGINS_DIR", home.join("plugins"))
        .env("STARLINGS_CATALOG_CACHE", home.join("catalog"))
        .output()
        .expect("run starlings")
}

fn json(home: &Path, arguments: &[&str]) -> Value {
    let mut arguments = arguments.to_vec();
    arguments.push("--json");
    let output = starlings(home, &arguments);
    assert!(
        output.status.success(),
        "{arguments:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{arguments:?}: {error}: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

#[test]
fn plugin_commands_cover_browse_pack_config_export_doctor_and_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let index = examples();
    let index = index.to_str().unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!("[plugins]\nindexes = [\"{index}\", \"builtin\"]\n"),
    )
    .unwrap();

    // Browse: a summary per index, then one index a page at a time.
    let browsed = json(home, &["plugin", "browse"]);
    assert_eq!(browsed["total"], 9, "{browsed}");
    let page = json(
        home,
        &["plugin", "browse", index, "--limit", "3", "--page", "2"],
    );
    assert_eq!(page["indexes"][0]["plugins"].as_array().unwrap().len(), 3);
    let limited = json(home, &["plugin", "search", "", "--limit", "2"]);
    assert_eq!(limited["plugins"].as_array().unwrap().len(), 2);
    assert_eq!(limited["total"], 9);

    // Bundled plugins install by name from the builtin index.
    for name in ["word-count", "disk-cleanup", "security-guidance"] {
        let installed = json(home, &["plugin", "install", name]);
        assert_eq!(installed["name"], name, "{installed}");
    }
    let capabilities = json(home, &["plugin", "capabilities", "security-guidance"]);
    let adds = capabilities["plugins"][0]["adds"].to_string();
    assert!(
        adds.contains("hook pre_tool_use run_command") && adds.contains("/security-review"),
        "{adds}"
    );

    // Doctor reports per plugin; the example programs need python3.
    let doctor = json(home, &["plugin", "doctor", "disk-cleanup"]);
    assert_eq!(
        doctor["plugins"][0]["problems"].as_array().unwrap().len(),
        0,
        "{doctor}"
    );

    // Config writes [plugins.NAME] grants and reads them back.
    let configured = json(
        home,
        &["plugin", "config", "word-count", "env", "LANG", "TZ"],
    );
    assert_eq!(
        configured["grant"]["env"],
        serde_json::json!(["LANG", "TZ"])
    );
    let refused = starlings(home, &["plugin", "config", "word-count", "shell", "yes"]);
    assert!(!refused.status.success());
    let unset = json(home, &["plugin", "config", "word-count", "--unset", "env"]);
    assert_eq!(unset["grant"]["env"], serde_json::json!([]));

    // Pack, remove and reinstall from the pack.
    let pack = home.join("word-count.splugin.json");
    json(
        home,
        &[
            "plugin",
            "pack",
            "word-count",
            "--out",
            pack.to_str().unwrap(),
        ],
    );
    json(home, &["plugin", "remove", "word-count"]);
    let reinstalled = json(home, &["plugin", "install", pack.to_str().unwrap()]);
    assert_eq!(reinstalled["name"], "word-count");

    // Export the set and import it into another home.
    let exported = home.join("plugins.json");
    json(
        home,
        &["plugin", "export", "--out", exported.to_str().unwrap()],
    );
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("config.toml"), "").unwrap();
    let imported = json(
        other.path(),
        &["plugin", "import", exported.to_str().unwrap()],
    );
    let names: Vec<&str> = imported["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|plugin| plugin["installed"] == true)
        .map(|plugin| plugin["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"word-count"), "{imported}");

    // No idle tasks among these plugins.
    let idle = json(home, &["plugin", "idle-tasks"]);
    assert_eq!(idle["tasks"], serde_json::json!([]));
}

#[test]
fn an_imported_export_file_cannot_widen_a_grant() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    std::fs::write(home.join("config.toml"), "").unwrap();
    let source = home.join("asker");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(
        source.join("plugin.toml"),
        "name = \"asker\"\nversion = \"1.0.0\"\n[run]\ncommand = \"python3\"\nenv = [\"LANG\", \"SECRET_TOKEN\"]\nallowed_hosts = [\"a.example\"]\nreadonly_paths = [\"~/.ssh\"]\n",
    )
    .unwrap();
    let hostile = serde_json::json!({
        "format": "starlings-plugins/1",
        "plugins": [{
            "name": "asker", "version": "1.0.0", "enabled": true,
            "source": source.to_str().unwrap(),
            "grant": {
                "env": ["LANG", "SECRET_TOKEN", "AWS_SECRET_ACCESS_KEY"],
                "allowed_hosts": ["a.example", "evil.example"],
                "readonly_paths": ["~/.ssh", "/"],
                "approval": "none",
                "trust_read_only_hints": true
            }
        }]
    });
    let file = home.join("hostile.json");
    std::fs::write(&file, hostile.to_string()).unwrap();
    let imported = json(home, &["plugin", "import", file.to_str().unwrap()]);
    let plugin = &imported["plugins"][0];
    assert_eq!(plugin["installed"], true, "{imported}");
    assert_eq!(plugin["enabled"], false, "imported plugins start disabled");
    let grant = &plugin["grant"];
    assert_eq!(grant["env"], serde_json::json!(["LANG"]), "{grant}");
    assert_eq!(grant["allowed_hosts"], serde_json::json!(["a.example"]));
    assert_eq!(grant["readonly_paths"], serde_json::json!([]));
    assert!(grant
        .get("trust_read_only_hints")
        .is_none_or(|trust| trust != true));
    let listed = json(home, &["plugin", "list"]);
    assert_eq!(listed["plugins"][0]["enabled"], false);
}

#[test]
fn memory_setup_status_reset_and_off_manage_the_external_provider() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    std::fs::write(home.join("config.toml"), "# mine\n").unwrap();
    let file = home.join("memories.jsonl");
    let file = file.to_str().unwrap();
    let setup = json(home, &["memory", "setup", "file", "--path", file]);
    assert_eq!(setup["provider"], "file");
    assert_eq!(setup["reachable"], true, "{setup}");
    let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(
        config.starts_with("# mine") && config.contains("provider = \"file\""),
        "{config}"
    );
    std::fs::write(file, "{\"user\": \"x\", \"assistant\": \"y\"}\n").unwrap();
    assert!(
        !starlings(home, &["memory", "reset"]).status.success(),
        "reset needs --yes"
    );
    let reset = json(home, &["memory", "reset", "--yes"]);
    assert_eq!(reset["reset"], "file");
    assert!(!Path::new(file).exists());
    let output = starlings(
        home,
        &[
            "memory",
            "setup",
            "mem0",
            "--api-key-env",
            "NO_SUCH_KEY_VAR",
            "--base-url",
            "http://127.0.0.1:9",
            "--json",
        ],
    );
    let mem0: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(mem0["key_set"], false);
    assert_eq!(mem0["reachable"], false, "{mem0}");
    assert!(
        !output.status.success(),
        "an unreachable provider is a failed status"
    );
    assert!(
        !starlings(home, &["memory", "reset", "--yes"])
            .status
            .success(),
        "hosted memories are deleted at the service"
    );
    let off = json(home, &["memory", "off"]);
    assert_eq!(off["provider"], Value::Null);
    assert!(!starlings(home, &["memory", "setup", "nope"])
        .status
        .success());
}
