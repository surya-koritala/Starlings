//! The pages beside the chat (`starlings_cli::app` commands for settings,
//! keys, conversations, jobs, logs, channels, extensions, files, models and
//! usage) against a real kernel and conversation hub with a scripted model.

mod support;

use std::sync::Arc;

use serde_json::{json, Value};
use starlings_cli::app::{App, Surface};
use support::{Reply, Rig, PROVIDER};

async fn app_for(rig: &Rig) -> Arc<App> {
    let config = kernel::config::Config {
        data_dir: rig.data_dir.clone(),
        llm_provider: PROVIDER.into(),
        default_model: "scripted-model".into(),
        setup_complete: true,
        ..kernel::config::Config::default()
    };
    let path = rig.data_dir.join("config.toml");
    std::fs::write(
        &path,
        format!(
            "llm_provider = \"{PROVIDER}\"\ndefault_model = \"scripted-model\"\ndata_dir = {:?}\nsetup_complete = true\n\n[api_keys]\n",
            rig.data_dir.display().to_string()
        ),
    )
    .unwrap();
    App::start(
        Arc::clone(&rig.kernel),
        rig.hub.clone(),
        config,
        path,
        Surface::Web,
    )
    .await
    .unwrap()
}

async fn call(app: &App, command: &str, args: Value) -> Value {
    app.call(command, args, &|_| {})
        .await
        .unwrap_or_else(|error| panic!("{command}: {error}"))
}

async fn fails(app: &App, command: &str, args: Value) -> String {
    app.call(command, args, &|_| {}).await.unwrap_err()
}

async fn turn(app: &App, thread: &str, input: &str) -> Value {
    call(
        app,
        "start_turn",
        json!({"thread": thread, "input": input, "mode": "direct"}),
    )
    .await
}

fn key<'a>(schema: &'a Value, name: &str) -> &'a Value {
    schema["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == name)
        .unwrap_or_else(|| panic!("no key {name}"))
}

#[tokio::test]
async fn every_configuration_key_is_listed_and_a_change_is_validated_and_applied() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    let schema = call(&app, "config_schema", json!({})).await;
    assert_eq!(key(&schema, "default_model")["value"], "scripted-model");
    assert_eq!(key(&schema, "browser.enabled")["kind"], "boolean");
    assert!(schema["keys"].as_array().unwrap().len() > 100);

    call(
        &app,
        "config_set",
        json!({"key": "default_model", "value": "scripted-two"}),
    )
    .await;
    assert_eq!(
        call(&app, "bootstrap", json!({})).await["model"],
        "scripted-two"
    );
    call(
        &app,
        "config_set",
        json!({"key": "language", "value": "de"}),
    )
    .await;
    assert_eq!(call(&app, "bootstrap", json!({})).await["language"], "de");

    let error = fails(
        &app,
        "config_set",
        json!({"key": "max_browse_chars", "value": "lots"}),
    )
    .await;
    assert!(error.contains("max_browse_chars"), "{error}");
    let raw = call(&app, "config_raw", json!({})).await;
    let text = raw["text"].as_str().unwrap();
    assert!(text.contains("scripted-two") && !text.contains("lots"));

    let error = fails(&app, "config_save_raw", json!({"text": "llm_provider = ["})).await;
    assert!(error.starts_with("not saved"), "{error}");
    call(
        &app,
        "config_save_raw",
        json!({"text": text.replace("scripted-two", "scripted-three")}),
    )
    .await;
    assert_eq!(
        call(&app, "bootstrap", json!({})).await["model"],
        "scripted-three"
    );
    assert_eq!(
        call(&app, "config_unset", json!({"key": "language"})).await["removed"],
        true
    );
}

#[tokio::test]
async fn conversations_are_searched_renamed_pinned_archived_exported_imported_and_deleted() {
    let rig = Rig::new(|call| Reply::Text(format!("Answer about {}", call.prompt))).await;
    let app = app_for(&rig).await;
    let first = rig.agent.to_string();
    turn(&app, &first, "tell me about zebras").await;
    let second = call(&app, "new_session", json!({})).await["thread"]
        .as_str()
        .unwrap()
        .to_string();
    turn(&app, &second, "tell me about quokkas").await;

    let hits = call(&app, "session_search", json!({"query": "quokkas"})).await;
    assert_eq!(hits.as_array().unwrap().len(), 1, "{hits}");
    assert_eq!(hits[0]["thread"], second);
    assert_eq!(
        call(&app, "session_search", json!({"query": "\" OR ("})).await,
        json!([])
    );

    call(
        &app,
        "session_rename",
        json!({"thread": first, "title": "  Striped   horses "}),
    )
    .await;
    call(
        &app,
        "session_pin",
        json!({"thread": first, "pinned": true}),
    )
    .await;
    let sessions = call(&app, "sessions", json!({})).await;
    assert_eq!(
        sessions[0]["thread"], first,
        "the pinned one is first: {sessions}"
    );
    assert_eq!(sessions[0]["title"], "Striped horses");
    assert_eq!(sessions[0]["pinned"], true);

    call(
        &app,
        "session_archive",
        json!({"thread": second, "archived": true}),
    )
    .await;
    assert_eq!(
        call(&app, "sessions", json!({}))
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let archived = call(&app, "sessions", json!({"archived": true})).await;
    assert_eq!(archived[0]["thread"], second);

    let markdown = call(&app, "session_export", json!({"thread": first})).await;
    assert_eq!(markdown["filename"], "striped-horses.md");
    let content = markdown["content"].as_str().unwrap();
    assert!(content.starts_with("# Striped horses\n"), "{content}");
    assert!(
        content.contains("## You\n\ntell me about zebras")
            && content.contains("## Starlings\n\nAnswer about")
    );
    let exported = call(
        &app,
        "session_export",
        json!({"thread": first, "format": "json"}),
    )
    .await;

    let imported = call(&app, "session_import", json!({"json": exported["content"]})).await;
    let third = imported["thread"].as_str().unwrap().to_string();
    assert_ne!(third, first);
    let opened = call(&app, "open_session", json!({"thread": third})).await;
    assert_eq!(
        opened["history"][0]["content"], "tell me about zebras",
        "{opened}"
    );
    turn(&app, &third, "and their stripes?").await;
    let seen = rig
        .recorder
        .transcripts
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert!(
        seen.iter()
            .any(|(_, text)| text.contains("tell me about zebras")),
        "the imported messages are the new conversation's context: {seen:?}"
    );

    call(&app, "session_delete", json!({"thread": first})).await;
    let left: Vec<String> = call(&app, "sessions", json!({}))
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["thread"].as_str().unwrap().to_string())
        .collect();
    assert!(!left.contains(&first), "{left:?}");
    assert!(fails(&app, "session_export", json!({"thread": first}))
        .await
        .contains("no messages"));
}

#[tokio::test]
async fn jobs_are_added_edited_run_and_removed() {
    let rig = Rig::new(|call| Reply::Text(format!("Done: {}", call.prompt))).await;
    let app = app_for(&rig).await;
    call(
        &app,
        "job_add",
        json!({"schedule": "every 2h", "prompt": "Summarize the open issues"}),
    )
    .await;
    let jobs = call(&app, "jobs", json!({})).await;
    let id = jobs["jobs"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(jobs["jobs"][0]["prompt"], "Summarize the open issues");

    let edited = call(
        &app,
        "job_edit",
        json!({"id": id, "prompt": "Summarize the closed issues", "schedule": "every 3h"}),
    )
    .await;
    assert_eq!(edited["id"], id);
    assert_eq!(edited["prompt"], "Summarize the closed issues");
    assert!(
        fails(&app, "job_edit", json!({"id": id, "schedule": "whenever"}))
            .await
            .len()
            > 3
    );
    assert_eq!(
        call(&app, "job_show", json!({"id": id})).await["schedule"],
        "every 3h"
    );

    let started = call(&app, "job_run", json!({"id": id})).await;
    assert_eq!(started["by"], "this process");
    let mut job = Value::Null;
    for _ in 0..200 {
        job = call(&app, "job_show", json!({"id": id})).await;
        if job["last_status"] == "ok" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(job["last_status"], "ok", "{job}");
    assert_eq!(job["last_output"], "Done: Summarize the closed issues");
    assert_eq!(job["run_count"], 1);

    call(&app, "job_remove", json!({"id": id})).await;
    assert_eq!(call(&app, "jobs", json!({})).await["jobs"], json!([]));
}

#[tokio::test]
async fn files_stay_under_their_root_and_respect_the_read_only_setting() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    let roots = call(&app, "file_roots", json!({})).await;
    assert!(roots
        .as_array()
        .unwrap()
        .iter()
        .any(|root| root["name"] == "data"));

    call(&app, "file_mkdir", json!({"root": "data", "path": "notes"})).await;
    call(
        &app,
        "file_write",
        json!({"root": "data", "path": "notes/a.txt", "text": "hello"}),
    )
    .await;
    call(
        &app,
        "file_write",
        json!({"root": "data", "path": "notes/b.bin", "base64": "/wD+"}),
    )
    .await;
    let listing = call(&app, "files", json!({"root": "data", "path": "notes"})).await;
    let names: Vec<&str> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a.txt", "b.bin"]);
    assert_eq!(
        call(
            &app,
            "file_read",
            json!({"root": "data", "path": "notes/a.txt"})
        )
        .await["text"],
        "hello"
    );
    assert_eq!(
        call(
            &app,
            "file_read",
            json!({"root": "data", "path": "notes/b.bin"})
        )
        .await["base64"],
        "/wD+"
    );

    for path in ["../outside.txt", "notes/../../outside.txt", "/etc/passwd"] {
        let error = fails(&app, "file_read", json!({"root": "data", "path": path})).await;
        assert!(
            error.contains("leaves its root") || error.contains("does not exist"),
            "{path}: {error}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc", rig.data_dir.join("notes/link")).unwrap();
        let error = fails(&app, "files", json!({"root": "data", "path": "notes/link"})).await;
        assert!(error.contains("leaves its root"), "{error}");
        // A link as the last part is never written through: neither a
        // dangling one nor one to a file outside the root, by upload,
        // create or edit.
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("target.txt");
        std::os::unix::fs::symlink(&target, rig.data_dir.join("notes/dangling")).unwrap();
        std::fs::write(outside.path().join("kept.txt"), "kept").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("kept.txt"),
            rig.data_dir.join("notes/out"),
        )
        .unwrap();
        for path in ["notes/dangling", "notes/out"] {
            for body in [json!({"text": "x"}), json!({"base64": "/wD+"})] {
                let mut args = json!({"root": "data", "path": path});
                args.as_object_mut()
                    .unwrap()
                    .extend(body.as_object().unwrap().clone());
                let error = fails(&app, "file_write", args).await;
                assert!(error.contains("is a link"), "{path}: {error}");
            }
            let error = fails(&app, "file_mkdir", json!({"root": "data", "path": path})).await;
            assert!(error.contains("is a link"), "{path}: {error}");
        }
        assert!(!target.exists());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("kept.txt")).unwrap(),
            "kept"
        );
        for link in ["notes/link", "notes/dangling", "notes/out"] {
            std::fs::remove_file(rig.data_dir.join(link)).unwrap();
        }
    }
    assert!(
        fails(&app, "file_delete", json!({"root": "data", "path": ""}))
            .await
            .contains("root")
    );

    call(
        &app,
        "config_set",
        json!({"key": "dashboard.files_writable", "value": false}),
    )
    .await;
    let error = fails(
        &app,
        "file_write",
        json!({"root": "data", "path": "notes/c.txt", "text": "x"}),
    )
    .await;
    assert!(error.contains("read-only"), "{error}");
    call(
        &app,
        "config_set",
        json!({"key": "dashboard.files_writable", "value": true}),
    )
    .await;
    call(
        &app,
        "file_delete",
        json!({"root": "data", "path": "notes"}),
    )
    .await;
    assert!(
        fails(&app, "files", json!({"root": "data", "path": "notes"}))
            .await
            .contains("does not exist")
    );
}

#[tokio::test]
async fn logs_are_tailed_and_filtered() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    assert_eq!(call(&app, "logs", json!({})).await["file"], Value::Null);
    std::fs::create_dir_all(rig.data_dir.join("logs")).unwrap();
    let lines: String = (1..=50)
        .map(|n| {
            format!(
                "2026-12-09T10:00:{n:02}Z {} line {n}\n",
                if n % 10 == 0 { "ERROR" } else { " INFO" }
            )
        })
        .collect();
    std::fs::write(rig.data_dir.join("logs/starlings.log"), lines).unwrap();
    let all = call(&app, "logs", json!({"lines": 5})).await;
    assert_eq!(all["file"], "starlings.log");
    assert_eq!(all["lines"].as_array().unwrap().len(), 5);
    assert!(all["lines"][4].as_str().unwrap().ends_with("line 50"));
    let errors = call(
        &app,
        "logs",
        json!({"file": "starlings.log", "level": "error"}),
    )
    .await;
    assert_eq!(errors["lines"].as_array().unwrap().len(), 5);
    let filtered = call(&app, "logs", json!({"filter": "LINE 17"})).await;
    assert_eq!(filtered["lines"].as_array().unwrap().len(), 1);
    assert!(fails(&app, "logs", json!({"file": "../config.toml"}))
        .await
        .contains("no log file"));
}

#[tokio::test]
async fn channels_are_configured_paired_and_validated() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    let before = call(&app, "channels", json!({})).await;
    assert_eq!(before["running"], false);
    assert!(before["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .all(|platform| platform["enabled"] == false));

    call(
        &app,
        "channel_save",
        json!({"platform": "telegram", "settings": {"enabled": true, "allowed_users": ["42"]}}),
    )
    .await;
    let error = fails(
        &app,
        "channel_save",
        json!({"platform": "telegram", "settings": {"enabled": true, "nonsense": 1}}),
    )
    .await;
    assert!(error.starts_with("not saved"), "{error}");
    assert!(fails(
        &app,
        "channel_save",
        json!({"platform": "pager", "settings": {}})
    )
    .await
    .contains("unknown platform"));
    let after = call(&app, "channels", json!({})).await;
    let telegram = after["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|platform| platform["name"] == "telegram")
        .unwrap();
    assert_eq!(telegram["enabled"], true);
    assert_eq!(telegram["settings"]["allowed_users"], json!(["42"]));
    assert_eq!(telegram["pairing"], false);

    let pairing = call(&app, "channel_pair", json!({"platform": "telegram"})).await;
    assert!(pairing["text"]
        .as_str()
        .unwrap()
        .contains(pairing["code"].as_str().unwrap()));
    let paired = call(&app, "channels", json!({})).await;
    assert!(paired["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .any(|platform| platform["pairing"] == true));

    call(
        &app,
        "channel_save",
        json!({"platform": "telegram", "settings": null}),
    )
    .await;
    let cleared = call(&app, "channels", json!({})).await;
    assert!(cleared["platforms"]
        .as_array()
        .unwrap()
        .iter()
        .all(|platform| platform["configured"] == false));
}

#[tokio::test]
async fn usage_by_day_models_extensions_and_the_system_report() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    turn(&app, &rig.agent.to_string(), "hello").await;
    let insights = call(&app, "insights", json!({"days": 7})).await;
    assert_eq!(insights["active_days"], 1, "{insights}");
    assert_eq!(insights["turns"], 1);
    assert_eq!(insights["by_model"][0]["model"], "scripted-model");
    assert_eq!(
        insights["by_day"][0]["day"],
        chrono::Utc::now().format("%Y-%m-%d").to_string()
    );

    let extensions = call(&app, "extensions", json!({})).await;
    assert!(
        extensions["packages"].is_array()
            && extensions["mcp"].is_array()
            && extensions["hooks"].is_array()
    );

    let system = call(&app, "system", json!({})).await;
    assert_eq!(system["surface"], "web");
    assert_eq!(system["model"], "scripted-model");

    let keys = call(&app, "keys", json!({})).await;
    assert!(keys["providers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|provider| provider["id"] == "anthropic"));
    assert!(
        fails(&app, "key_set", json!({"provider": "nope", "key": "k"}))
            .await
            .contains("not a provider")
    );

    let thread = call(&app, "default_thread", json!({})).await;
    assert_eq!(thread, rig.agent.to_string());
    assert!(fails(&app, "mcp_remove", json!({"name": "absent"}))
        .await
        .contains("absent"));
    assert!(fails(&app, "no_such_command", json!({}))
        .await
        .contains("unknown command"));
}

#[tokio::test]
async fn a_backup_is_made_now_and_listed() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    let before = call(&app, "backups", json!({})).await;
    assert_eq!(before["backups"], json!([]));
    let made = call(&app, "backup_now", json!({})).await;
    let name = made["name"].as_str().unwrap();
    assert!(name.starts_with("manual-"), "{made}");
    let after = call(&app, "backups", json!({})).await;
    assert!(after["backups"]
        .as_array()
        .unwrap()
        .iter()
        .any(|backup| backup["name"] == name && backup["size"].as_u64() > Some(0)));
}
