//! Profiles keep configurations, data (jobs, gateway state) and stored
//! tokens apart; `starlings gateway setup` stores a token and turns the
//! platform on in the selected profile only.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::json;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

const STARLINGS: &str = env!("CARGO_BIN_EXE_starlings");

fn starlings(home: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Output {
    let mut command = Command::new(STARLINGS);
    command
        .args(args)
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("STARLINGS_CONFIG")
        .env_remove("STARLINGS_PROFILE")
        .env("STARLINGS_CREDENTIAL_STORE", "file")
        .env("NO_PROXY", "127.0.0.1,localhost");
    for key in [
        "HOME",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        command.env(key, home);
    }
    command.envs(env.iter().copied());
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn ok(output: Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

/// The configuration directory `starlings profile list` reports for
/// `name`: where the binary itself puts the profile.
fn profile_dir(listing: &str, name: &str) -> PathBuf {
    listing
        .lines()
        .find_map(|line| {
            let mut words = line.trim_start_matches(['*', ' ']).splitn(2, ' ');
            (words.next() == Some(name)).then(|| PathBuf::from(words.next().unwrap().trim()))
        })
        .unwrap_or_else(|| panic!("no profile {name} in {listing}"))
}

// Windows takes the configuration and data folders from the Known Folder
// API, which no environment variable redirects, so this test would create
// and switch profiles in the real user's folders there.
#[cfg_attr(
    windows,
    ignore = "profile folders cannot be redirected per process on Windows"
)]
#[tokio::test(flavor = "multi_thread")]
async fn profiles_keep_jobs_gateway_settings_and_tokens_apart() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let run = |args: &[&str], env: &[(&str, &str)], stdin: &str| starlings(home, args, env, stdin);

    let created = ok(run(&["profile", "create", "work"], &[], ""));
    assert!(created.contains("Created profile 'work'"), "{created}");
    assert!(!run(&["profile", "create", "work"], &[], "")
        .status
        .success());
    assert!(!run(&["profile", "create", "Bad Name"], &[], "")
        .status
        .success());
    assert!(!run(&["--profile", "missing", "jobs", "list"], &[], "")
        .status
        .success());
    let listed = ok(run(&["profile", "list"], &[], ""));
    assert!(
        listed.contains("* default") && listed.contains("  work"),
        "{listed}"
    );

    // A job in `work` is not in the default profile.
    let added = ok(run(
        &[
            "--profile",
            "work",
            "jobs",
            "add",
            "every 1h",
            "check the build",
        ],
        &[],
        "",
    ));
    assert!(added.starts_with("Added job"), "{added}");
    assert!(ok(run(&["jobs", "list"], &[], "")).starts_with("No jobs"));
    assert!(
        ok(run(&["jobs", "list"], &[("STARLINGS_PROFILE", "work")], ""))
            .contains("check the build")
    );
    assert!(ok(run(&["jobs", "list", "--profile=work"], &[], "")).contains("check the build"));
    assert!(
        !run(&["jobs", "list"], &[("STARLINGS_PROFILE", "../x")], "")
            .status
            .success()
    );

    // `profile use` changes the default choice; the flag still wins.
    ok(run(&["profile", "use", "work"], &[], ""));
    assert!(ok(run(&["jobs", "list"], &[], "")).contains("check the build"));
    assert!(ok(run(&["--profile", "default", "jobs", "list"], &[], "")).starts_with("No jobs"));
    assert!(
        !run(&["profile", "delete", "work", "--yes"], &[], "")
            .status
            .success(),
        "the profile in use is kept"
    );
    ok(run(&["profile", "use", "default"], &[], ""));

    // Gateway setup stores the token in `work` only.
    let telegram = MockServer::start().await;
    Mock::given(path("/botSECRET-TOKEN/getMe"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "result": {"username": "workbot"}})),
        )
        .mount(&telegram)
        .await;
    let listing = ok(run(&["profile", "list"], &[], ""));
    let work_config = profile_dir(&listing, "work");
    let default_config = profile_dir(&listing, "default");
    assert!(work_config.starts_with(&default_config), "{listing}");
    std::fs::write(
        work_config.join("gateway.toml"),
        format!("[telegram]\napi_base = \"{}\"\n", telegram.uri()),
    )
    .unwrap();
    let setup = ok(run(
        &["--profile", "work", "gateway", "setup", "telegram"],
        &[],
        "SECRET-TOKEN\n",
    ));
    assert!(
        setup.contains("@workbot") && setup.contains("/pair "),
        "{setup}"
    );
    let keys = std::fs::read_to_string(work_config.join("credentials.json")).unwrap();
    assert!(keys.contains("SECRET-TOKEN"));
    assert!(!default_config.join("credentials.json").exists());
    let work_status = ok(run(&["--profile", "work", "gateway", "status"], &[], ""));
    assert!(
        work_status.contains("telegram  on; owner not paired"),
        "{work_status}"
    );
    assert!(work_status.contains("check the build"), "{work_status}");
    let default_status = ok(run(&["gateway", "status"], &[], ""));
    assert!(
        default_status.contains("telegram  not set up"),
        "{default_status}"
    );
    assert!(!default_status.contains("SECRET"));

    // Deleting removes the profile's configuration and data.
    assert!(
        !run(&["profile", "delete", "work"], &[], "")
            .status
            .success(),
        "needs --yes"
    );
    ok(run(&["profile", "delete", "work", "--yes"], &[], ""));
    assert!(!work_config.exists());
    assert!(!ok(run(&["profile", "list"], &[], "")).contains("work"));
}
