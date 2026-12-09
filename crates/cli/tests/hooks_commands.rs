//! `starlings hooks`: the event table, the configured hooks, a test run of
//! a `url` hook against a local server, and the check that hooks can run.

use std::path::PathBuf;
use std::process::Output;

use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const STARLINGS: &str = env!("CARGO_BIN_EXE_starlings");

struct Scratch(PathBuf);

impl Scratch {
    fn new(hooks: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("starlings-hooks-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        let config = format!(
            "llm_provider = \"llamacpp\"\ndefault_model = \"default\"\ndata_dir = {:?}\n{hooks}\n[api_keys]\n",
            path.join("data").to_string_lossy()
        );
        std::fs::write(path.join("config.toml"), config).unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str]) -> Output {
        std::process::Command::new(STARLINGS)
            .args([
                "hooks",
                "--config",
                &self.0.join("config.toml").to_string_lossy(),
            ])
            .args(args)
            .output()
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn events_lists_every_event_and_what_a_reply_can_do() {
    let scratch = Scratch::new("");
    let output = scratch.run(&["events", "--json"]);
    assert!(output.status.success());
    let events: Vec<Value> = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(events.len(), 48);
    let find = |name: &str| events.iter().find(|event| event["event"] == name).unwrap();
    assert_eq!(find("pre_tool_use")["reply"], "deny (fails closed)");
    assert_eq!(find("post_llm_call")["reply"], "observe");
    assert_eq!(find("pre_gateway_dispatch")["reply"], "deny or add context");
    assert_eq!(find("stream_delta")["waits_by_default"], false);
    let text = stdout(&scratch.run(&["events"]));
    assert!(text.contains("session_fork") && text.contains("task_blocked"));
    let empty = stdout(&scratch.run(&["list"]));
    assert!(empty.contains("No hooks"), "{empty}");
    assert_eq!(scratch.run(&["bogus"]).status.code(), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn list_test_and_doctor_work_on_a_url_hook() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/llm"))
        .and(body_partial_json(
            json!({"event": "post_llm_call", "model": "m1", "hook": "notify"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"seen": true})))
        .expect(1)
        .mount(&server)
        .await;
    let scratch = Scratch::new(&format!(
        "[[hooks]]\nname = \"notify\"\nevent = \"post_llm_call\"\nurl = \"{}/llm\"\n\n[[hooks]]\nname = \"down\"\nevent = \"turn_end\"\nurl = \"http://127.0.0.1:1/none\"\ntimeout_ms = 2000\n",
        server.uri()
    ));
    let scratch = std::sync::Arc::new(scratch);
    let run = |args: &'static [&'static str]| {
        let scratch = std::sync::Arc::clone(&scratch);
        async move {
            tokio::task::spawn_blocking(move || scratch.run(args))
                .await
                .unwrap()
        }
    };
    let listed = run(&["list", "--json"]).await;
    let listed: Value = serde_json::from_str(&stdout(&listed)).unwrap();
    assert_eq!(listed["hooks"][0]["name"], "notify");
    assert_eq!(listed["hooks"][0]["kind"], "url");
    assert_eq!(listed["hooks"][0]["blocking"], false);
    assert_eq!(listed["hooks"][1]["blocking"], true);

    let tested = run(&[
        "test",
        "post_llm_call",
        "--payload",
        "{\"model\":\"m1\"}",
        "--json",
    ])
    .await;
    assert!(tested.status.success(), "{tested:?}");
    let tested: Value = serde_json::from_str(&stdout(&tested)).unwrap();
    assert_eq!(tested["runs"][0]["run"]["outcome"], "ok");
    assert_eq!(tested["runs"][0]["reply"]["seen"], true);

    let failed = run(&["test", "turn_end"]).await;
    assert_eq!(failed.status.code(), Some(1));
    assert!(stdout(&failed).contains("down: failed"), "{failed:?}");
    assert_eq!(run(&["test", "no_such_event"]).await.status.code(), Some(2));

    // Two url hooks need no sandbox, so the check passes everywhere.
    let doctor = run(&["doctor"]).await;
    assert!(doctor.status.success(), "{doctor:?}");
    assert!(stdout(&doctor).contains("2 hook(s) configured"));
}

#[test]
fn doctor_reports_an_invalid_hook() {
    let scratch =
        Scratch::new("[[hooks]]\nevent = \"turn_end\"\ncommand = [\"/no/such/starlings-hook\"]\n");
    let output = scratch.run(&["doctor"]);
    // The configuration itself is refused: an invalid hook stops start-up.
    assert_ne!(output.status.code(), Some(0));
    let all = format!(
        "{}{}",
        stdout(&output),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(all.contains("starlings-hook"), "{all}");
}

#[test]
fn revoke_removes_a_hook_by_name_or_address() {
    let scratch = Scratch::new(
        "[[hooks]]\nname = \"audit\"\nevent = \"turn_end\"\nurl = \"http://127.0.0.1:9/a\"\n\n[[hooks]]\nname = \"keep\"\nevent = \"turn_end\"\nurl = \"http://127.0.0.1:9/k\"\n\n[[hooks]]\nevent = \"session_start\"\nurl = \"http://127.0.0.1:9/s\"\n",
    );
    let revoked = scratch.run(&["revoke", "audit"]);
    assert!(revoked.status.success(), "{revoked:?}");
    assert!(stdout(&revoked).contains("Revoked 1 hook"));
    let by_url = scratch.run(&["revoke", "http://127.0.0.1:9/s", "--json"]);
    let by_url: Value = serde_json::from_str(&stdout(&by_url)).unwrap();
    assert_eq!(by_url["revoked"], 1);
    let listed: Value = serde_json::from_str(&stdout(&scratch.run(&["list", "--json"]))).unwrap();
    assert_eq!(listed["hooks"].as_array().unwrap().len(), 1);
    assert_eq!(listed["hooks"][0]["name"], "keep");
    assert_eq!(scratch.run(&["revoke", "audit"]).status.code(), Some(1));
    assert_eq!(scratch.run(&["revoke"]).status.code(), Some(2));

    let workspace = scratch.0.join("ws");
    std::fs::create_dir_all(workspace.join(".starlings")).unwrap();
    std::fs::write(
        workspace.join(".starlings/hooks.toml"),
        "[[hooks]]\nname = \"lint\"\nevent = \"turn_end\"\ncommand = [\"./lint.sh\"]\n",
    )
    .unwrap();
    let ws = scratch.run(&[
        "revoke",
        "./lint.sh",
        "--workspace",
        &workspace.to_string_lossy(),
    ]);
    assert!(ws.status.success(), "{ws:?}");
    let left = std::fs::read_to_string(workspace.join(".starlings/hooks.toml")).unwrap();
    assert!(!left.contains("lint"), "{left}");
}
