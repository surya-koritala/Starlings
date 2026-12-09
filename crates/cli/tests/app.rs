//! The chat backend of the desktop app and the web dashboard
//! (`starlings_cli::app`) against a real kernel and conversation hub with a
//! scripted, streaming model: turns go over the wire, slash commands run the
//! terminal chat's own code, and the web server streams the same calls.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use starlings_cli::app::web::{serve, WebOptions};
use starlings_cli::app::{App, Surface};
use support::{Reply, Rig, PROVIDER};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

async fn app_for(rig: &Rig) -> Arc<App> {
    let config = kernel::config::Config {
        data_dir: rig.data_dir.clone(),
        llm_provider: PROVIDER.into(),
        default_model: "scripted-model".into(),
        setup_complete: true,
        ..kernel::config::Config::default()
    };
    let path = rig.data_dir.join("config.toml");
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

fn thread(rig: &Rig) -> String {
    rig.agent.to_string()
}

/// Start a turn; its items arrive on the receiver.
fn start_turn(
    app: &Arc<App>,
    args: Value,
) -> (
    tokio::task::JoinHandle<Result<Value, String>>,
    mpsc::UnboundedReceiver<Value>,
) {
    let (sender, items) = mpsc::unbounded_channel();
    let app = Arc::clone(app);
    let task = tokio::spawn(async move {
        let send = move |item: Value| {
            let _ = sender.send(item);
        };
        app.call("start_turn", args, &send).await
    });
    (task, items)
}

async fn next_kind(items: &mut mpsc::UnboundedReceiver<Value>, kind: &str) -> Value {
    loop {
        let item = tokio::time::timeout(Duration::from_secs(30), items.recv())
            .await
            .expect("the turn stalled")
            .expect("the turn ended first");
        if item["item"] == kind {
            return item;
        }
    }
}

async fn call(app: &App, command: &str, args: Value) -> Value {
    app.call(command, args, &|_| {}).await.unwrap()
}

#[tokio::test]
async fn a_turn_streams_its_text_and_reports_usage_in_the_header() {
    let rig = Rig::new(|_| Reply::stream(10, &["Hello ", "from ", "the model."], 5)).await;
    let app = app_for(&rig).await;
    let (turn, mut items) = start_turn(
        &app,
        json!({"thread": thread(&rig), "input": "hi", "mode": "direct", "turn_id": "t-1"}),
    );
    let first = next_kind(&mut items, "agent_message_delta").await;
    assert_eq!(first["delta"], "Hello ");
    let result = turn.await.unwrap().unwrap();
    assert_eq!(result["content"], "Hello from the model.");
    assert_eq!(result["stop_reason"], "completed");
    assert_eq!(result["header"]["provider"], PROVIDER);
    assert!(result["header"]["tokens"].as_u64().unwrap() > 0, "{result}");
    assert_eq!(result["header"]["prompt_tokens"], 1000);
}

#[tokio::test]
async fn a_tool_approval_pauses_the_turn_until_it_is_answered_once() {
    let rig = Rig::with_profile("elevated", |call| {
        if call.tool_results.is_empty() {
            Reply::Tool("delete_file", json!({"path": "victim.txt"}))
        } else {
            Reply::Text("deleted it".into())
        }
    })
    .await;
    let victim = rig.workspace.join("victim.txt");
    std::fs::write(&victim, "x").unwrap();
    let app = app_for(&rig).await;
    let (turn, mut items) = start_turn(&app, json!({"thread": thread(&rig), "input": "clean up"}));
    let request = next_kind(&mut items, "server_request").await;
    let request = &request["request"];
    assert_eq!(request["body"]["kind"], "tool_approval");
    assert!(victim.exists());
    let resolution = call(
        &app,
        "answer",
        json!({"thread": thread(&rig), "request_id": request["request_id"], "answer": {"decision": "approve"}}),
    )
    .await;
    assert_eq!(resolution, "approved");
    let result = turn.await.unwrap().unwrap();
    assert_eq!(result["content"], "deleted it");
    assert!(!victim.exists());
    // A grant is single-use: answering again is refused.
    assert!(app
        .call(
            "answer",
            json!({"thread": thread(&rig), "request_id": request["request_id"], "answer": {"decision": "approve"}}),
            &|_| {},
        )
        .await
        .is_err());
}

#[tokio::test]
async fn a_denied_call_is_not_run() {
    let rig = Rig::with_profile("elevated", |call| {
        if call.tool_results.is_empty() {
            Reply::Tool("delete_file", json!({"path": "victim.txt"}))
        } else {
            Reply::Text("understood".into())
        }
    })
    .await;
    let victim = rig.workspace.join("victim.txt");
    std::fs::write(&victim, "x").unwrap();
    let app = app_for(&rig).await;
    let (turn, mut items) = start_turn(&app, json!({"thread": thread(&rig), "input": "clean up"}));
    let request = next_kind(&mut items, "server_request").await;
    call(
        &app,
        "answer",
        json!({"thread": thread(&rig), "request_id": request["request"]["request_id"], "answer": {"decision": "deny", "reason": "no"}}),
    )
    .await;
    turn.await.unwrap().unwrap();
    assert!(victim.exists());
}

#[tokio::test]
async fn steering_joins_the_running_turn_and_stop_ends_one() {
    let rig = Rig::new(|call| {
        if call.prompt.contains("look at the tests instead") {
            return Reply::Text("looking at the tests".into());
        }
        if call.prompt.contains("wait forever") {
            return Reply::Hold("thinking".into());
        }
        Reply::After(
            Duration::from_millis(150),
            Box::new(Reply::Tool("list_directory", json!({"path": "."}))),
        )
    })
    .await;
    let app = app_for(&rig).await;
    let (turn, mut items) = start_turn(
        &app,
        json!({"thread": thread(&rig), "input": "look around", "turn_id": "steer-1"}),
    );
    next_kind(&mut items, "turn_started").await;
    let mut accepted = false;
    for _ in 0..100 {
        let queued = call(
            &app,
            "steer",
            json!({"thread": thread(&rig), "turn_id": "steer-1", "text": "look at the tests instead"}),
        )
        .await;
        if queued == true {
            accepted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(accepted);
    next_kind(&mut items, "steering_applied").await;
    assert_eq!(
        turn.await.unwrap().unwrap()["content"],
        "looking at the tests"
    );

    let (turn, mut items) = start_turn(
        &app,
        json!({"thread": thread(&rig), "input": "wait forever", "turn_id": "stop-1"}),
    );
    next_kind(&mut items, "agent_message_delta").await;
    let accepted = call(
        &app,
        "interrupt",
        json!({"thread": thread(&rig), "turn_id": "stop-1"}),
    )
    .await;
    assert_eq!(accepted, true);
    let result = tokio::time::timeout(Duration::from_secs(30), turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result["stop_reason"], "interrupted");
}

#[tokio::test]
async fn conversations_are_listed_and_resumed_with_their_history() {
    let rig = Rig::new(|call| Reply::Text(format!("echo {}", call.prompt))).await;
    let app = app_for(&rig).await;
    let (turn, _items) = start_turn(
        &app,
        json!({"thread": thread(&rig), "input": "remember the plan"}),
    );
    turn.await.unwrap().unwrap();
    let created = call(&app, "new_session", json!({})).await;
    let new_thread = created["thread"].as_str().unwrap().to_string();
    assert_ne!(new_thread, thread(&rig));

    let sessions = call(&app, "sessions", json!({"current": new_thread})).await;
    let listed = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["thread"] == thread(&rig))
        .expect("the first conversation is listed");
    assert_eq!(listed["title"], "remember the plan");

    let opened = call(&app, "open_session", json!({"thread": thread(&rig)})).await;
    let history = opened["history"].as_array().unwrap();
    assert_eq!(history[0]["role"], "user");
    assert_eq!(history[0]["content"], "remember the plan");
    assert_eq!(history[1]["content"], "echo remember the plan");
    // The resumed conversation takes another turn and keeps its context.
    let (turn, _items) = start_turn(&app, json!({"thread": thread(&rig), "input": "and then?"}));
    turn.await.unwrap().unwrap();
    let transcript = rig
        .recorder
        .transcripts
        .lock()
        .unwrap()
        .last()
        .cloned()
        .unwrap();
    assert!(transcript
        .iter()
        .any(|(_, text)| text == "remember the plan"));
}

#[tokio::test]
async fn slash_commands_are_the_terminal_chats_own() {
    let rig = Rig::with_profile("elevated", |call| {
        if call.tool_results.is_empty() {
            Reply::Tool(
                "write_file",
                json!({"path": "notes.txt", "content": "hello"}),
            )
        } else {
            Reply::Text("done".into())
        }
    })
    .await;
    let app = app_for(&rig).await;
    let boot = call(&app, "bootstrap", json!({})).await;
    let commands: Vec<&str> = boot["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["usage"].as_str().unwrap())
        .collect();
    assert_eq!(
        commands.len(),
        starlings_cli::slash::catalog().len() - 1,
        "every command but /quit"
    );
    let help = call(
        &app,
        "command",
        json!({"thread": thread(&rig), "line": "/help"}),
    )
    .await;
    assert!(help["lines"].as_array().unwrap().len() > 10);
    let id = call(
        &app,
        "command",
        json!({"thread": thread(&rig), "line": "/id"}),
    )
    .await;
    assert_eq!(id["lines"][0], thread(&rig));

    // `/dry-run on`, then the changing call is judged, not run.
    let on = call(
        &app,
        "command",
        json!({"thread": thread(&rig), "line": "/dry-run on"}),
    )
    .await;
    assert!(on["lines"][0].as_str().unwrap().starts_with("Dry run on"));
    assert_eq!(
        call(&app, "header", json!({"thread": thread(&rig)})).await["dry_run"],
        true
    );
    let (turn, _items) = start_turn(
        &app,
        json!({"thread": thread(&rig), "input": "write a note"}),
    );
    turn.await.unwrap().unwrap();
    assert!(!rig.workspace.join("notes.txt").exists());

    // Devices are granted only at a terminal.
    let refused = call(
        &app,
        "command",
        json!({"thread": thread(&rig), "line": "/peripheral approve 1"}),
    )
    .await;
    assert!(refused["lines"][0]
        .as_str()
        .unwrap()
        .contains("terminal command"));

    // `/clear` moves the window to a new conversation.
    let cleared = call(
        &app,
        "command",
        json!({"thread": thread(&rig), "line": "/clear"}),
    )
    .await;
    assert_eq!(cleared["effect"]["kind"], "switched");
    assert_ne!(cleared["thread"], thread(&rig));
}

#[tokio::test]
async fn a_dry_run_command_turns_changing_calls_into_judgements() {
    let rig = Rig::with_profile("elevated", |call| {
        if call.tool_results.is_empty() {
            Reply::Tool("write_file", json!({"path": "x.txt", "content": "x"}))
        } else {
            Reply::Text("ok".into())
        }
    })
    .await;
    let app = app_for(&rig).await;
    call(
        &app,
        "command",
        json!({"thread": thread(&rig), "line": "/dry-run on"}),
    )
    .await;
    let (turn, mut items) = start_turn(&app, json!({"thread": thread(&rig), "input": "write"}));
    let completed = next_kind(&mut items, "tool_call_completed").await;
    assert!(
        completed["result_preview"]
            .as_str()
            .unwrap()
            .contains("\"dry_run\":true"),
        "{completed}"
    );
    turn.await.unwrap().unwrap();
    assert!(!rig.workspace.join("x.txt").exists());
}

#[tokio::test]
async fn panels_list_memory_skills_mcp_usage_and_jobs() {
    use kernel::context::{FactCategory, MemoryScope, MemorySource, NewMemory};
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    rig.kernel
        .context_manager
        .remember(
            rig.agent,
            NewMemory::unverified(
                "Tests run with make check.",
                FactCategory::Fact,
                MemoryScope::Global,
                MemorySource::AgentInference,
            ),
        )
        .await
        .unwrap();
    let memory = call(&app, "memory", json!({"thread": thread(&rig)})).await;
    let entry = &memory[0];
    assert_eq!(entry["content"], "Tests run with make check.");
    assert_eq!(entry["pinned"], false);
    let pinned = call(
        &app,
        "memory_pin",
        json!({"thread": thread(&rig), "id": entry["short_id"]}),
    )
    .await;
    assert!(pinned.as_str().unwrap().starts_with("Pinned"), "{pinned}");
    assert_eq!(
        call(&app, "memory", json!({"thread": thread(&rig)})).await[0]["pinned"],
        true
    );
    let forgotten = call(
        &app,
        "memory_forget",
        json!({"thread": thread(&rig), "id": entry["id"]}),
    )
    .await;
    assert!(
        forgotten.as_str().unwrap().starts_with("Forgotten"),
        "{forgotten}"
    );
    assert_eq!(
        call(&app, "memory", json!({"thread": thread(&rig)})).await,
        json!([])
    );
    assert!(app
        .call(
            "memory_pin",
            json!({"thread": thread(&rig), "id": "abcd ef"}),
            &|_| {}
        )
        .await
        .is_err());

    assert!(call(&app, "skills", json!({"thread": thread(&rig)}))
        .await
        .is_array());
    assert_eq!(call(&app, "mcp", json!({})).await, json!([]));
    let jobs = call(&app, "jobs", json!({})).await;
    assert_eq!(jobs["available"], true);
    assert_eq!(jobs["jobs"], json!([]));
    let job = kernel::timers::new_job(
        kernel::context::DEFAULT_TENANT,
        "every 2h",
        "Summarize the open issues",
        None,
        "operator",
        chrono::Utc::now(),
    )
    .unwrap();
    rig.kernel
        .context_manager
        .insert_scheduled_job(&job)
        .unwrap();
    let listed = &call(&app, "jobs", json!({})).await["jobs"][0];
    assert_eq!(listed["id"], job.id.as_str());
    assert_eq!(listed["schedule"], "every 2h");
    assert_eq!(listed["prompt"], "Summarize the open issues");
    assert_eq!(listed["paused"], false);
    assert!(listed["next_run"].is_string(), "{listed}");
    call(&app, "job_pause", json!({"id": job.id})).await;
    assert_eq!(
        call(&app, "jobs", json!({})).await["jobs"][0]["paused"],
        true
    );
    call(&app, "job_resume", json!({"id": job.id})).await;
    assert_eq!(
        call(&app, "jobs", json!({})).await["jobs"][0]["paused"],
        false
    );
    call(&app, "job_remove", json!({"id": job.id})).await;
    assert_eq!(call(&app, "jobs", json!({})).await["jobs"], json!([]));
    assert!(app
        .call("job_pause", json!({"id": job.id}), &|_| {})
        .await
        .is_err());

    let (turn, _items) = start_turn(&app, json!({"thread": thread(&rig), "input": "hi"}));
    turn.await.unwrap().unwrap();
    let usage = call(&app, "usage", json!({})).await;
    assert!(usage["tokens"].as_u64().unwrap() > 0, "{usage}");
    assert_eq!(usage["conversations"][0]["thread"], thread(&rig));

    // An MCP server added from the panel lands in the configuration file.
    let added = call(
        &app,
        "mcp_add",
        json!({"name": "docs", "url": "https://mcp.example.com/mcp"}),
    )
    .await;
    assert_eq!(added["added"], "docs");
    let text = std::fs::read_to_string(rig.data_dir.join("config.toml")).unwrap();
    assert!(text.contains("mcp.example.com"), "{text}");
    assert!(app
        .call(
            "mcp_add",
            json!({"name": "Bad Name", "url": "https://x.example"}),
            &|_| {}
        )
        .await
        .is_err());
}

#[tokio::test]
async fn an_image_is_refused_with_the_kernels_reason_before_the_turn() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    let error = app
        .call(
            "start_turn",
            json!({"thread": thread(&rig), "input": "what is this", "images": [{"media_type": "image/png", "data": "bm90IGFuIGltYWdl"}]}),
            &|_| {},
        )
        .await
        .unwrap_err();
    assert!(error.contains("image"), "{error}");
}

#[tokio::test]
async fn setup_uses_the_setup_commands_own_steps() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let app = app_for(&rig).await;
    let catalog = call(&app, "setup_catalog", json!({})).await;
    assert!(catalog["providers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|provider| provider["id"] == "anthropic"));
    // An OpenAI-compatible server needs its address; setup says so.
    let error = app
        .call(
            "setup_save",
            json!({"provider": "openai-compatible", "model": "m", "test": false}),
            &|_| {},
        )
        .await
        .unwrap_err();
    assert!(error.contains("address"), "{error}");
    let saved = call(
        &app,
        "setup_save",
        json!({"provider": "local", "model": "qwen3:8b", "base_url": "http://127.0.0.1:9", "test": false}),
    )
    .await;
    assert_eq!(saved["provider"], "local");
    let text = std::fs::read_to_string(rig.data_dir.join("config.toml")).unwrap();
    assert!(text.contains("llm_provider = \"local\""), "{text}");
    assert!(text.contains("setup_complete = true"), "{text}");
    assert_eq!(
        call(&app, "bootstrap", json!({})).await["provider"],
        "local"
    );
}

async fn web(rig: &Rig) -> (String, &'static str) {
    const TOKEN: &str = "test-token-0123456789abcdef";
    let app = app_for(rig).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(serve(
        listener,
        app,
        WebOptions {
            token: TOKEN.into(),
            ..WebOptions::default()
        },
    ));
    (address, TOKEN)
}

async fn http(address: &str, request: String) -> (String, String) {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut response))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8_lossy(&response).into_owned();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (head.to_string(), body.to_string())
}

fn post(address: &str, host: &str, token: Option<&str>, body: &Value) -> String {
    let body = body.to_string();
    let _ = address;
    format!(
        "POST /api/call HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\n\r\n{body}",
        token.map(|token| format!("Authorization: Bearer {token}\r\n")).unwrap_or_default(),
        body.len()
    )
}

#[tokio::test]
async fn the_web_server_needs_its_token_and_a_loopback_host_and_streams_a_turn() {
    let rig = Rig::new(|_| Reply::stream(10, &["one ", "two ", "three"], 5)).await;
    let (address, token) = web(&rig).await;
    let call_body =
        json!({"command": "start_turn", "args": {"thread": thread(&rig), "input": "count"}});

    let (head, _) = http(
        &address,
        format!("GET / HTTP/1.1\r\nHost: {address}\r\n\r\n"),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains("Content-Security-Policy"), "{head}");

    let (head, _) = http(&address, post(&address, &address, None, &call_body)).await;
    assert!(head.starts_with("HTTP/1.1 401"), "{head}");
    let (head, _) = http(
        &address,
        post(
            &address,
            &address,
            Some("wrong-token-wrong-token-xx"),
            &call_body,
        ),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 401"), "{head}");
    let (head, _) = http(
        &address,
        post(&address, "evil.example", Some(token), &call_body),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 421"), "{head}");
    let cross = post(&address, &address, Some(token), &call_body).replace(
        "Content-Type",
        "Origin: http://evil.example\r\nContent-Type",
    );
    let (head, _) = http(&address, cross).await;
    assert!(head.starts_with("HTTP/1.1 403"), "{head}");
    assert!(
        rig.recorder.prompts.lock().unwrap().is_empty(),
        "no turn ran"
    );

    let (head, body) = http(&address, post(&address, &address, Some(token), &call_body)).await;
    assert!(head.contains("application/x-ndjson"), "{head}");
    let lines: Vec<Value> = body
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(Value::is_object)
        .collect();
    assert!(lines
        .iter()
        .any(|line| line["event"]["item"] == "agent_message_delta"));
    let last = lines.last().unwrap();
    assert_eq!(last["result"]["content"], "one two three", "{body}");
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Time from the model's first delta to the client receiving it, through
/// the backend and through the web server, against the bare wire stream.
#[tokio::test]
#[ignore = "measurement; run with --ignored --nocapture"]
async fn first_token_overhead_against_the_bare_stream() {
    let words: Vec<String> = (0..400).map(|index| format!("word{index} ")).collect();
    let rig = Rig::new(move |_| Reply::Stream {
        first: Duration::from_millis(50),
        chunks: words.clone(),
        gap: Duration::from_millis(1),
    })
    .await;
    let app = app_for(&rig).await;
    let (mut backend, mut overall) = (Vec::new(), Vec::new());
    for round in 0..10 {
        let seen = Arc::new(Mutex::new(None::<Instant>));
        let count = Arc::new(Mutex::new(0usize));
        let (seen_in, count_in) = (Arc::clone(&seen), Arc::clone(&count));
        let started = Instant::now();
        let send = move |item: Value| {
            if item["item"] == "agent_message_delta" {
                seen_in.lock().unwrap().get_or_insert_with(Instant::now);
                *count_in.lock().unwrap() += 1;
            }
        };
        app.call(
            "start_turn",
            json!({"thread": thread(&rig), "input": format!("go {round}")}),
            &send,
        )
        .await
        .unwrap();
        let first_delta = *rig.recorder.first_delta.lock().unwrap().last().unwrap();
        backend.push(ms(seen.lock().unwrap().unwrap() - first_delta));
        overall.push(ms(started.elapsed()));
    }
    let (address, token) = web(&rig).await;
    let mut web_first = Vec::new();
    for round in 0..10 {
        let mut stream = tokio::net::TcpStream::connect(&address).await.unwrap();
        let request = post(
            &address,
            &address,
            Some(token),
            &json!({"command": "start_turn", "args": {"thread": thread(&rig), "input": format!("web {round}")}}),
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 8192];
        let seen = loop {
            let read = stream.read(&mut chunk).await.unwrap();
            assert!(read > 0);
            buffer.extend_from_slice(&chunk[..read]);
            if String::from_utf8_lossy(&buffer).contains("agent_message_delta") {
                break Instant::now();
            }
        };
        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).await.unwrap();
        let first_delta = *rig.recorder.first_delta.lock().unwrap().last().unwrap();
        web_first.push(ms(seen - first_delta));
    }
    let median = |samples: &mut Vec<f64>| {
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        samples[samples.len() / 2]
    };
    println!(
        "perf: first delta to backend client median {:.2} ms; to web client median {:.2} ms; 400-delta turn median {:.1} ms",
        median(&mut backend),
        median(&mut web_first),
        median(&mut overall)
    );
}

/// The `desktop_ui` tools: offered while a window runs the conversation's
/// turn, carried to that window as `ui_action` items and answered with
/// `ui_answer`. In guarded mode `desktop_project` open asks for the exact
/// folder, and the file-system root is refused even when approved.
#[tokio::test]
async fn desktop_ui_tools_reach_the_window_running_the_turn() {
    let rig = Rig::new(|call| match call.tool_results.len() {
        0 => Reply::Tool("focus_pane", json!({"pane": "terminal"})),
        1 => Reply::Tool("desktop_project", json!({"action": "open", "path": "/"})),
        2 => Reply::Tool("desktop_project", json!({"action": "open", "path": "site"})),
        _ => Reply::Text(call.tool_results.join("\n")),
    })
    .await;
    assert_eq!(
        rig.kernel.security_mode(),
        kernel::config::SecurityMode::Guarded
    );
    rig.kernel.resource_broker.drivers().attach(&rig.kernel);
    std::fs::create_dir(rig.workspace.join("site")).unwrap();
    let offered = |names: Vec<String>| names.iter().any(|name| name == "focus_pane");
    assert!(!offered(
        rig.kernel
            .agent_offered_tool_names(rig.agent)
            .await
            .unwrap()
    ));
    let app = app_for(&rig).await;
    // Registered, but no window shows the conversation yet.
    assert!(!offered(
        rig.kernel
            .agent_offered_tool_names(rig.agent)
            .await
            .unwrap()
    ));
    let (turn, mut items) = start_turn(&app, json!({"thread": thread(&rig), "input": "show me"}));
    let action = next_kind(&mut items, "ui_action").await;
    assert_eq!(action["tool"], "focus_pane");
    assert_eq!(action["arguments"], json!({"pane": "terminal"}));
    assert!(offered(
        rig.kernel
            .agent_offered_tool_names(rig.agent)
            .await
            .unwrap()
    ));
    let answered = call(
        &app,
        "ui_answer",
        json!({"id": action["id"], "result": {"focused": "terminal"}}),
    )
    .await;
    assert_eq!(answered, true);
    let approve = |request: Value| {
        let app = &app;
        let thread = thread(&rig);
        async move {
            let request = &request["request"];
            assert_eq!(request["body"]["kind"], "tool_approval");
            call(
                app,
                "answer",
                json!({"thread": thread, "request_id": request["request_id"], "answer": {"decision": "approve"}}),
            )
            .await
        }
    };
    // `/` is asked for and, though approved, never reaches the window.
    approve(next_kind(&mut items, "server_request").await).await;
    // A workspace folder is asked for, then opened.
    approve(next_kind(&mut items, "server_request").await).await;
    let open = next_kind(&mut items, "ui_action").await;
    assert_eq!(open["tool"], "desktop_project");
    let folder = std::fs::canonicalize(rig.workspace.join("site")).unwrap();
    assert_eq!(open["arguments"]["path"], folder.display().to_string());
    call(
        &app,
        "ui_answer",
        json!({"id": open["id"], "result": {"opening": true}}),
    )
    .await;
    let result = turn.await.unwrap().unwrap();
    let content = result["content"].as_str().unwrap();
    assert!(content.contains("focused"), "{content}");
    assert!(content.contains("cannot be a project folder"), "{content}");
    assert!(content.contains("opening"), "{content}");
    // The turn is over: the window is detached again.
    assert!(!offered(
        rig.kernel
            .agent_offered_tool_names(rig.agent)
            .await
            .unwrap()
    ));
}

/// In open mode `desktop_project` open takes any folder without asking; the
/// mode's approval is what the receipt records.
#[tokio::test]
async fn in_open_mode_a_project_folder_outside_the_workspace_opens_without_asking() {
    let rig = Rig::new(|call| match call.tool_results.len() {
        0 => Reply::Tool("desktop_project", json!({"action": "open", "path": ".."})),
        _ => Reply::Text(call.tool_results.join("\n")),
    })
    .await;
    rig.kernel
        .set_security_mode(kernel::config::SecurityMode::Open);
    rig.kernel.resource_broker.drivers().attach(&rig.kernel);
    let app = app_for(&rig).await;
    let (turn, mut items) = start_turn(&app, json!({"thread": thread(&rig), "input": "switch"}));
    let open = loop {
        let item = next_any(&mut items).await;
        assert_ne!(item["item"], "server_request", "open mode asked: {item}");
        if item["item"] == "ui_action" {
            break item;
        }
    };
    let parent = std::fs::canonicalize(rig.workspace.join("..")).unwrap();
    assert_eq!(open["arguments"]["path"], parent.display().to_string());
    call(
        &app,
        "ui_answer",
        json!({"id": open["id"], "result": {"opening": true}}),
    )
    .await;
    let result = turn.await.unwrap().unwrap();
    assert!(result["content"].as_str().unwrap().contains("opening"));
}

async fn next_any(items: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(30), items.recv())
        .await
        .expect("the turn stalled")
        .expect("the turn ended first")
}

/// A dashboard behind a reverse proxy at this machine's loopback address.
async fn proxied_web(rig: &Rig) -> (String, &'static str) {
    const SECRET: &str = "proxy-secret-0123456789abcdefgh";
    let app = app_for(rig).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(serve(
        listener,
        app,
        WebOptions {
            token: "test-token-0123456789abcdef".into(),
            public_url: Some("https://agent.example.com".into()),
            trusted_proxies: vec!["127.0.0.1".parse().unwrap()],
            proxy_secret: Some(SECRET.into()),
            proxy_user_header: Some("x-forwarded-user".into()),
            proxy_users: vec!["ada".into()],
            ..WebOptions::default()
        },
    ));
    (address, SECRET)
}

fn proxied(host: &str, headers: &[(&str, &str)]) -> String {
    let extra: String = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    post("", host, None, &json!({"command": "bootstrap", "args": {}}))
        .replace("Content-Type", &format!("{extra}Content-Type"))
}

#[tokio::test]
async fn a_proxied_sign_in_needs_the_proxy_secret_and_the_public_host() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let (address, secret) = proxied_web(&rig).await;
    let public = "agent.example.com";
    let status = |head: String| head.lines().next().unwrap_or_default().to_string();

    // A local process (or a rebinding page) at the proxy's own address,
    // naming a user without the secret.
    let (head, _) = http(&address, proxied(public, &[("X-Forwarded-User", "ada")])).await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "forged user header: {}",
        status(head)
    );
    let (head, _) = http(&address, proxied(&address, &[("X-Forwarded-User", "ada")])).await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "forged user header on loopback: {}",
        status(head)
    );

    let (head, _) = http(
        &address,
        proxied(
            public,
            &[
                (
                    "X-Starlings-Proxy-Secret",
                    "wrong-secret-0123456789abcdefgh",
                ),
                ("X-Forwarded-User", "ada"),
            ],
        ),
    )
    .await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "wrong secret: {}",
        status(head)
    );

    // A rebinding-style host is refused before anything else, with or
    // without the secret.
    for headers in [
        vec![("X-Forwarded-User", "ada")],
        vec![
            ("X-Starlings-Proxy-Secret", secret),
            ("X-Forwarded-User", "ada"),
        ],
    ] {
        let (head, _) = http(&address, proxied("rebind.evil.example", &headers)).await;
        assert!(
            head.starts_with("HTTP/1.1 421"),
            "foreign host: {}",
            status(head)
        );
    }

    // The right secret on a host that is not the public one signs nobody in.
    let (head, _) = http(
        &address,
        proxied(
            &address,
            &[
                ("X-Starlings-Proxy-Secret", secret),
                ("X-Forwarded-User", "ada"),
            ],
        ),
    )
    .await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "secret with the wrong host: {}",
        status(head)
    );

    // A user the proxy may not name, and a foreign origin.
    let (head, _) = http(
        &address,
        proxied(
            public,
            &[
                ("X-Starlings-Proxy-Secret", secret),
                ("X-Forwarded-User", "mallory"),
            ],
        ),
    )
    .await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "unlisted user: {}",
        status(head)
    );
    let (head, _) = http(
        &address,
        proxied(
            public,
            &[
                ("X-Starlings-Proxy-Secret", secret),
                ("X-Forwarded-User", "ada"),
                ("Origin", "https://evil.example"),
            ],
        ),
    )
    .await;
    assert!(
        head.starts_with("HTTP/1.1 403"),
        "foreign origin: {}",
        status(head)
    );

    let (head, body) = http(
        &address,
        proxied(
            public,
            &[
                ("X-Starlings-Proxy-Secret", secret),
                ("X-Forwarded-User", "ada"),
                ("Origin", "https://agent.example.com"),
            ],
        ),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{}", status(head));
    assert!(body.contains("\"surface\":\"web\""), "{body}");
}

/// An account signs in at `/login`; its session calls the API like the
/// dashboard token, ends with `/api/logout`, and with sign-in required the
/// dashboard token alone is refused.
#[tokio::test]
async fn accounts_sign_in_to_the_dashboard_and_sign_out() {
    let rig = Rig::new(|_| Reply::stream(10, &["hello"], 5)).await;
    let accounts = starlings_cli::app::accounts::Accounts::open(&rig.data_dir);
    accounts.register("ada", "correct horse").unwrap();
    for require in [false, true] {
        let app = app_for(&rig).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        tokio::spawn(serve(
            listener,
            app,
            WebOptions {
                token: "dashboard-token-0123456789".into(),
                login: Some(std::sync::Arc::new(starlings_cli::app::web::Login {
                    accounts: starlings_cli::app::accounts::Accounts::open(&rig.data_dir),
                    require,
                    session_hours: 1,
                })),
                ..WebOptions::default()
            },
        ));
        let (head, body) = http(
            &address,
            format!("GET /login HTTP/1.1\r\nHost: {address}\r\n\r\n"),
        )
        .await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(body.contains("name=\"password\""), "{body}");
        let form = |password: &str| {
            let body = format!("user=ada&password={}", password.replace(' ', "+"));
            format!(
                "POST /login HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let (head, _) = http(&address, form("wrong password")).await;
        assert!(head.starts_with("HTTP/1.1 401"), "{head}");
        let (head, _) = http(&address, form("correct horse")).await;
        assert!(head.starts_with("HTTP/1.1 303"), "{head}");
        let session = head
            .lines()
            .find_map(|line| line.strip_prefix("Location: /#token="))
            .unwrap()
            .trim()
            .to_string();
        let bootstrap = json!({"command": "bootstrap", "args": {}});
        let (head, _) = http(
            &address,
            post(&address, &address, Some(&session), &bootstrap),
        )
        .await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let (head, _) = http(
            &address,
            post(
                &address,
                &address,
                Some("dashboard-token-0123456789"),
                &bootstrap,
            ),
        )
        .await;
        assert_eq!(head.starts_with("HTTP/1.1 200"), !require, "{head}");
        let logout = format!(
            "POST /api/logout HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {session}\r\nContent-Length: 0\r\n\r\n"
        );
        let (_, body) = http(&address, logout).await;
        assert!(body.contains("\"signed_out\":true"), "{body}");
        let (head, _) = http(
            &address,
            post(&address, &address, Some(&session), &bootstrap),
        )
        .await;
        assert!(head.starts_with("HTTP/1.1 401"), "{head}");
    }
}
