//! `starlings acp` end to end, in process: the agent on one end of a duplex
//! pipe, a hand-written JSON-RPC client on the other, a real kernel and a
//! scripted in-process model. No real ACP client is involved (see
//! `docs/ACP.md`).

#[allow(dead_code)]
#[path = "../../harness/tests/suite/common.rs"]
mod common;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::{kernel_at, main_phase, register, step_done, Call, Recorder, Reply};
use harness_server::{ConversationHub, HubConfig};
use kernel::AgentKernelImpl;
use serde_json::{json, Value};
use starlings_cli::acp::{self, AcpConfig};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

struct Client {
    #[allow(dead_code)]
    kernel: Arc<AgentKernelImpl>,
    recorder: Arc<Recorder>,
    workspace: PathBuf,
    writer: WriteHalf<DuplexStream>,
    reader: BufReader<ReadHalf<DuplexStream>>,
    next_id: u64,
    /// Messages read while waiting for something else.
    backlog: VecDeque<Value>,
    _dir: tempfile::TempDir,
    _agent: tokio::task::JoinHandle<std::io::Result<()>>,
}

async fn client(
    orchestrate: bool,
    profile: &str,
    script: impl Fn(&Call) -> Reply + Send + Sync + 'static,
) -> Client {
    client_with(
        AcpConfig {
            provider: common::PROVIDER.into(),
            profile: profile.into(),
            orchestrate,
            config: kernel::config::Config::default(),
        },
        script,
    )
    .await
}

async fn client_with(
    settings: AcpConfig,
    script: impl Fn(&Call) -> Reply + Send + Sync + 'static,
) -> Client {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let kernel = kernel_at(&dir.path().join("data"));
    let recorder = register(&kernel, script);
    let hub = ConversationHub::install(
        &kernel,
        HubConfig {
            default_provider: common::PROVIDER.into(),
            ..HubConfig::default()
        },
    );
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (agent_reader, agent_writer) = tokio::io::split(theirs);
    let agent = tokio::spawn(acp::serve(
        hub,
        Arc::clone(&kernel),
        settings,
        agent_reader,
        agent_writer,
    ));
    let (reader, writer) = tokio::io::split(ours);
    Client {
        kernel,
        recorder,
        workspace,
        writer,
        reader: BufReader::new(reader),
        next_id: 0,
        backlog: VecDeque::new(),
        _dir: dir,
        _agent: agent,
    }
}

impl Client {
    async fn write(&mut self, message: Value) {
        let mut line = serde_json::to_vec(&message).unwrap();
        line.push(b'\n');
        self.writer.write_all(&line).await.unwrap();
    }

    async fn read(&mut self) -> Value {
        if let Some(message) = self.backlog.pop_front() {
            return message;
        }
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(30), self.reader.read_line(&mut line))
            .await
            .expect("the agent stalled")
            .unwrap();
        assert_ne!(read, 0, "the agent closed the connection");
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["jsonrpc"], "2.0", "{message}");
        message
    }

    /// Send a request without waiting for its response.
    async fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.write(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        id
    }

    /// Read until the response to `id`, returning it and everything the
    /// agent sent before it. `on_request` answers the agent's own requests.
    async fn until_response(
        &mut self,
        id: u64,
        mut on_request: impl FnMut(&Value) -> Option<Value>,
    ) -> (Value, Vec<Value>) {
        let mut seen = Vec::new();
        loop {
            let message = self.read().await;
            if message.get("method").is_none() && message["id"] == json!(id) {
                return (message, seen);
            }
            if message.get("method").is_some() && message.get("id").is_some() {
                if let Some(result) = on_request(&message) {
                    self.write(json!({"jsonrpc": "2.0", "id": message["id"], "result": result}))
                        .await;
                }
            }
            seen.push(message);
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> (Value, Vec<Value>) {
        let id = self.send(method, params).await;
        self.until_response(id, |request| panic!("unexpected agent request: {request}"))
            .await
    }

    async fn initialize(&mut self) -> Value {
        let (response, _) = self
            .call(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": true}}}),
            )
            .await;
        response["result"].clone()
    }

    async fn new_session(&mut self) -> String {
        let cwd = self.workspace.to_string_lossy().to_string();
        let (response, _) = self
            .call("session/new", json!({"cwd": cwd, "mcpServers": []}))
            .await;
        response["result"]["sessionId"]
            .as_str()
            .unwrap_or_else(|| panic!("no session id in {response}"))
            .to_string()
    }
}

fn updates<'a>(messages: &'a [Value], kind: &str) -> Vec<&'a Value> {
    messages
        .iter()
        .filter(|message| message["method"] == "session/update")
        .map(|message| &message["params"]["update"])
        .filter(|update| update["sessionUpdate"] == kind)
        .collect()
}

fn text_of(messages: &[Value], kind: &str) -> String {
    updates(messages, kind)
        .iter()
        .filter_map(|update| update["content"]["text"].as_str())
        .collect()
}

fn prompt(session: &str, text: &str) -> Value {
    json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]})
}

#[tokio::test]
async fn initialize_negotiates_version_one_and_is_required_first() {
    let mut client = client(false, "standard", |_| Reply::Text("hi".into())).await;
    let (refused, _) = client.call("session/new", json!({"cwd": "/"})).await;
    assert_eq!(refused["error"]["code"], -32600, "{refused}");

    let result = client.initialize().await;
    assert_eq!(result["protocolVersion"], 1);
    assert_eq!(result["agentCapabilities"]["loadSession"], true);
    assert_eq!(
        result["agentCapabilities"]["promptCapabilities"],
        json!({"image": true, "audio": false, "embeddedContext": true})
    );
    assert_eq!(
        result["agentCapabilities"]["sessionCapabilities"],
        json!({"list": {}, "resume": {}, "fork": {}})
    );
    assert_eq!(result["agentInfo"]["name"], "starlings");

    let (unknown, _) = client.call("session/unknown", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);
    let (invalid, _) = client.call("session/new", json!({"cwd": "relative"})).await;
    assert_eq!(invalid["error"]["code"], -32602);
    // A line that is not JSON gets a parse error and the agent keeps going.
    client.writer.write_all(b"not json\n").await.unwrap();
    let error = client.read().await;
    assert_eq!(error["error"]["code"], -32700);
    assert!(!client.new_session().await.is_empty());
}

#[tokio::test]
async fn a_prompt_streams_tool_calls_and_the_answer() {
    let mut client = client(false, "standard", |call| match call.round() {
        0 => Reply::Tool("list_directory", json!({"path": "."})),
        _ => Reply::Text("one file: readme.txt".into()),
    })
    .await;
    std::fs::write(client.workspace.join("readme.txt"), "hi").unwrap();
    client.initialize().await;
    let session = client.new_session().await;
    let (response, seen) = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [
                {"type": "text", "text": "what is here?"},
                {"type": "resource_link", "uri": "file:///notes.md", "name": "notes"},
            ]}),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    for message in &seen {
        assert_eq!(message["method"], "session/update", "{message}");
        assert_eq!(message["params"]["sessionId"], session.as_str());
        assert!(message.get("id").is_none(), "updates are notifications");
    }
    let calls = updates(&seen, "tool_call");
    assert_eq!(calls.len(), 1, "{seen:#?}");
    assert_eq!(calls[0]["title"], "list_directory");
    assert_eq!(calls[0]["kind"], "read");
    assert_eq!(calls[0]["status"], "in_progress");
    assert_eq!(calls[0]["rawInput"]["path"], ".");
    let finished = updates(&seen, "tool_call_update");
    assert_eq!(finished.len(), 1, "{seen:#?}");
    assert_eq!(finished[0]["toolCallId"], calls[0]["toolCallId"]);
    assert_eq!(finished[0]["status"], "completed");
    assert!(finished[0]["content"][0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("readme.txt"));
    assert_eq!(
        text_of(&seen, "agent_message_chunk"),
        "one file: readme.txt"
    );
}

fn deleting(call: &Call) -> Reply {
    match call.round() {
        0 => Reply::Tool("delete_file", json!({"path": "victim.txt"})),
        _ => Reply::Text(format!("result: {}", call.tool_results.join(" | "))),
    }
}

#[tokio::test]
async fn a_call_that_needs_approval_asks_the_client_and_runs_once_when_allowed() {
    let mut client = client(false, "elevated", deleting).await;
    let victim = client.workspace.join("victim.txt");
    std::fs::write(&victim, "precious").unwrap();
    client.initialize().await;
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "clean up"))
        .await;
    let mut asked = Vec::new();
    let victim_then = victim.clone();
    let (response, seen) = client
        .until_response(id, |request| {
            assert_eq!(request["method"], "session/request_permission");
            assert!(victim_then.exists(), "nothing runs before the answer");
            asked.push(request.clone());
            Some(json!({"outcome": {"outcome": "selected", "optionId": "allow"}}))
        })
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert_eq!(asked.len(), 1);
    let params = &asked[0]["params"];
    assert_eq!(params["sessionId"], session.as_str());
    assert_eq!(params["toolCall"]["kind"], "delete");
    assert_eq!(params["toolCall"]["status"], "pending");
    assert_eq!(params["toolCall"]["rawInput"]["path"], "victim.txt");
    // Only single-use choices are offered.
    let kinds: Vec<&str> = params["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["allow_once", "reject_once"]);
    assert!(!victim.exists(), "the allowed call ran");
    // The permission request names the same call the updates do.
    let calls = updates(&seen, "tool_call");
    assert_eq!(calls[0]["toolCallId"], params["toolCall"]["toolCallId"]);
    let finished = updates(&seen, "tool_call_update");
    assert_eq!(finished.last().unwrap()["status"], "completed");
}

#[tokio::test]
async fn anything_but_an_explicit_allow_refuses_the_call() {
    for (answer, label) in [
        (
            json!({"outcome": {"outcome": "selected", "optionId": "reject"}}),
            "rejected",
        ),
        (
            json!({"outcome": {"outcome": "selected", "optionId": "allow_always"}}),
            "unknown option",
        ),
        (json!({"outcome": {"outcome": "cancelled"}}), "cancelled"),
        (json!({"unexpected": true}), "malformed"),
    ] {
        let mut client = client(false, "elevated", deleting).await;
        let victim = client.workspace.join("victim.txt");
        std::fs::write(&victim, "precious").unwrap();
        client.initialize().await;
        let session = client.new_session().await;
        let id = client
            .send("session/prompt", prompt(&session, "clean up"))
            .await;
        let (response, seen) = client.until_response(id, |_| Some(answer.clone())).await;
        assert!(victim.exists(), "{label}: the call must not run");
        assert_eq!(
            response["result"]["stopReason"], "end_turn",
            "{label}: {response}"
        );
        let finished = updates(&seen, "tool_call_update");
        assert_eq!(finished.last().unwrap()["status"], "failed", "{label}");
        assert!(
            text_of(&seen, "agent_message_chunk").contains("denied"),
            "{label}: the model is told the call was denied"
        );
    }

    // A client that answers the permission request with an error.
    let mut client = client(false, "elevated", deleting).await;
    let victim = client.workspace.join("victim.txt");
    std::fs::write(&victim, "precious").unwrap();
    client.initialize().await;
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "clean up"))
        .await;
    loop {
        let message = client.read().await;
        if message["method"] == "session/request_permission" {
            client
                .write(json!({"jsonrpc": "2.0", "id": message["id"],
                              "error": {"code": -32601, "message": "not supported"}}))
                .await;
            break;
        }
    }
    let (response, _) = client.until_response(id, |_| None).await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(victim.exists());
}

#[tokio::test]
async fn allow_always_installs_the_offered_session_rule() {
    let mut client = client(false, "standard", |call| match call.round() {
        0 => Reply::Tool("run_command", json!({"command": "git", "args": ["status"]})),
        1 => Reply::Tool(
            "run_command",
            json!({"command": "git", "args": ["status", "--short"]}),
        ),
        _ => Reply::Text("checked".into()),
    })
    .await;
    client.initialize().await;
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "check the repository"))
        .await;
    let mut asked = Vec::new();
    let (response, seen) = client
        .until_response(id, |request| {
            asked.push(request.clone());
            Some(json!({"outcome": {"outcome": "selected", "optionId": "allow_session"}}))
        })
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    // The rule covers `git status --short`: only the first call asked.
    assert_eq!(asked.len(), 1, "{asked:#?}");
    let options: Vec<(&str, &str)> = asked[0]["params"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| {
            (
                option["optionId"].as_str().unwrap(),
                option["kind"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        options,
        [
            ("allow", "allow_once"),
            ("allow_session", "allow_always"),
            ("reject", "reject_once")
        ]
    );
    let finished = updates(&seen, "tool_call_update");
    assert_eq!(finished.len(), 2, "{seen:#?}");
    for update in finished {
        let text = update["content"][0]["content"]["text"]
            .as_str()
            .unwrap_or("");
        assert!(!text.starts_with("denied"), "{update}");
    }
}

#[tokio::test]
async fn session_cancel_ends_the_prompt_as_cancelled() {
    let mut client = client(false, "standard", |call| {
        if call.prompt.contains("slow") {
            Reply::After(
                Duration::from_secs(60),
                Box::new(Reply::Text("late".into())),
            )
        } else {
            Reply::Text("quick".into())
        }
    })
    .await;
    client.initialize().await;
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "a slow one"))
        .await;
    // A second prompt on the same session is refused while one runs.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let second = client
        .send("session/prompt", prompt(&session, "another"))
        .await;
    let (refused, _) = client.until_response(second, |_| None).await;
    assert_eq!(refused["error"]["code"], -32600, "{refused}");

    client
        .write(json!({"jsonrpc": "2.0", "method": "session/cancel",
                      "params": {"sessionId": session}}))
        .await;
    let (response, _) = client.until_response(id, |_| None).await;
    assert_eq!(response["result"]["stopReason"], "cancelled", "{response}");

    // The session takes another prompt.
    let (response, seen) = client
        .call("session/prompt", prompt(&session, "now a fast one"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert_eq!(text_of(&seen, "agent_message_chunk"), "quick");
}

#[tokio::test]
async fn session_load_replays_the_conversation_and_continues_it() {
    let mut client = client(false, "standard", |call| {
        Reply::Text(format!("echo: {}", call.prompt))
    })
    .await;
    client.initialize().await;
    let session = client.new_session().await;
    let (response, _) = client
        .call(
            "session/prompt",
            prompt(&session, "remember the word heron"),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");

    let cwd = client.workspace.to_string_lossy().to_string();
    let (loaded, replay) = client
        .call(
            "session/load",
            json!({"sessionId": session, "cwd": cwd, "mcpServers": []}),
        )
        .await;
    assert!(loaded.get("error").is_none(), "{loaded}");
    assert_eq!(loaded["result"]["modes"]["currentModeId"], "direct");
    assert!(
        text_of(&replay, "user_message_chunk").contains("remember the word heron"),
        "{replay:#?}"
    );
    assert!(
        text_of(&replay, "agent_message_chunk").contains("echo: remember the word heron"),
        "{replay:#?}"
    );
    let (response, _) = client
        .call("session/prompt", prompt(&session, "and again"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");

    for bad in ["not-a-thread", "00000000-0000-4000-8000-000000000000"] {
        let (refused, _) = client
            .call("session/load", json!({"sessionId": bad, "cwd": "/"}))
            .await;
        assert_eq!(refused["error"]["code"], -32602, "{bad}: {refused}");
    }
    let (refused, _) = client.call("session/prompt", prompt("nope", "hi")).await;
    assert_eq!(refused["error"]["code"], -32602);
}

fn two_steps() -> Value {
    json!([
        {"id": "s1", "title": "look at the workspace", "detail": "list it", "role": "explorer",
         "tools": ["list_directory"], "changing": false},
        {"id": "s2", "title": "write the note", "detail": "write notes.txt", "role": "writer",
         "tools": ["write_file"], "depends_on": ["s1"], "changing": true},
    ])
}

fn note_script(call: &Call) -> Reply {
    if let Some(reply) = main_phase(call, "full", two_steps()) {
        return reply;
    }
    match (call.phase.as_str(), call.round()) {
        ("step s1", _) => step_done("the workspace is empty"),
        ("step s2", 0) => Reply::Tool(
            "write_file",
            json!({"path": "notes.txt", "content": "hello"}),
        ),
        ("step s2", _) => common::json_reply(json!({
            "status": "done", "summary": "wrote the note",
            "findings": [], "files_touched": ["notes.txt"], "open_questions": [],
        })),
        _ => Reply::Text("plain answer".into()),
    }
}

#[tokio::test]
async fn an_orchestrated_prompt_sends_the_plan_and_waits_for_permission() {
    let mut client = client(true, "standard", note_script).await;
    let note = client.workspace.join("notes.txt");
    client.initialize().await;
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "add a note"))
        .await;
    let mut asked = Vec::new();
    let note_then = note.clone();
    let (response, seen) = client
        .until_response(id, |request| {
            assert!(
                !note_then.exists(),
                "nothing changes before the plan is approved"
            );
            asked.push(request.clone());
            Some(json!({"outcome": {"outcome": "selected", "optionId": "allow"}}))
        })
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert_eq!(asked.len(), 1, "{asked:#?}");
    let call = &asked[0]["params"]["toolCall"];
    assert_eq!(call["toolCallId"], "plan-v1");
    assert_eq!(call["kind"], "other");
    assert!(call["content"][0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("== Report (plan version 1) =="));
    let plans = updates(&seen, "plan");
    assert!(!plans.is_empty(), "{seen:#?}");
    let entries = plans[0]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1]["content"], "write the note (changes state)");
    assert_eq!(entries[1]["status"], "pending");
    assert!(text_of(&seen, "agent_thought_chunk").contains("Plan version 1 approved."));
    // Each sub-agent is a `think` tool call that ends with its status.
    let subagents: Vec<&Value> = updates(&seen, "tool_call")
        .into_iter()
        .filter(|call| call["kind"] == "think")
        .collect();
    assert!(!subagents.is_empty(), "{seen:#?}");
    for subagent in &subagents {
        assert!(
            subagent["title"]
                .as_str()
                .unwrap()
                .contains("sub-agent on step s"),
            "{subagent}"
        );
        let id = &subagent["toolCallId"];
        let ended = updates(&seen, "tool_call_update")
            .into_iter()
            .find(|update| update["toolCallId"] == *id)
            .unwrap_or_else(|| panic!("{id} never ended: {seen:#?}"));
        assert_eq!(ended["status"], "completed", "{ended}");
    }
    assert!(text_of(&seen, "agent_message_chunk").contains("== Final report =="));
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "hello");

    // Rejecting a plan changes nothing.
    let mut client = self::client(true, "standard", note_script).await;
    let note = client.workspace.join("notes.txt");
    client.initialize().await;
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "add a note"))
        .await;
    let (response, _) = client
        .until_response(id, |_| {
            Some(json!({"outcome": {"outcome": "selected", "optionId": "reject"}}))
        })
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(!note.exists());
}

fn writing(call: &Call) -> Reply {
    match call.round() {
        0 => Reply::Tool(
            "write_file",
            json!({"path": "notes.txt", "content": "hello"}),
        ),
        _ => Reply::Text("wrote it".into()),
    }
}

#[tokio::test]
async fn slash_commands_list_rewind_undo_and_dry_run_without_reaching_the_model() {
    let mut client = client(false, "standard", writing).await;
    let note = client.workspace.join("notes.txt");
    client.initialize().await;
    let session = client.new_session().await;

    // The commands are announced once the client knows the session.
    let (response, seen) = client
        .call("session/prompt", prompt(&session, "write the note"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    let announced = updates(&seen, "available_commands_update");
    assert_eq!(announced.len(), 1, "{seen:#?}");
    let names: Vec<&str> = announced[0]["availableCommands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names[..7],
        [
            "checkpoints",
            "rewind",
            "undo",
            "dry-run",
            "skills",
            "receipt",
            "skill"
        ]
    );
    assert!(note.exists());

    // The latest turn's receipt, verified, in readable form.
    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/receipt"))
        .await;
    let receipt = text_of(&seen, "agent_message_chunk");
    assert!(receipt.starts_with("receipt   "), "{receipt}");
    assert!(receipt.contains("allowed       write_file"), "{receipt}");
    assert!(
        receipt.contains("files     1 changed\n  notes.txt"),
        "{receipt}"
    );
    assert!(receipt.contains("signature valid"), "{receipt}");
    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/receipt not-a-receipt"))
        .await;
    assert!(text_of(&seen, "agent_message_chunk").contains("not a run of this conversation"));

    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/checkpoints"))
        .await;
    let listed = text_of(&seen, "agent_message_chunk");
    assert!(listed.contains("write_file"), "{listed}");
    assert!(updates(&seen, "tool_call").is_empty());

    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/rewind --files"))
        .await;
    assert!(!note.exists(), "{}", text_of(&seen, "agent_message_chunk"));
    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/undo"))
        .await;
    assert_eq!(
        std::fs::read_to_string(&note).unwrap(),
        "hello",
        "{}",
        text_of(&seen, "agent_message_chunk")
    );
    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/skills"))
        .await;
    assert!(text_of(&seen, "agent_message_chunk").contains("No skills"));

    // Dry run: the next prompt's write is judged, not run.
    std::fs::remove_file(&note).unwrap();
    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/dry-run on"))
        .await;
    assert!(text_of(&seen, "agent_message_chunk").contains("Dry run on"));
    let (response, _) = client
        .call("session/prompt", prompt(&session, "write the note"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert!(!note.exists());
}

fn session_config(edit: impl FnOnce(&mut kernel::config::AcpSettings)) -> AcpConfig {
    let mut config = kernel::config::Config::default();
    edit(&mut config.acp);
    AcpConfig {
        provider: common::PROVIDER.into(),
        profile: "standard".into(),
        orchestrate: false,
        config,
    }
}

#[tokio::test]
async fn authentication_methods_are_offered_and_a_missing_provider_is_auth_required() {
    let mut ready = client(false, "standard", |_| Reply::Text("hi".into())).await;
    let result = ready.initialize().await;
    let methods = result["authMethods"].as_array().unwrap();
    assert_eq!(methods.len(), 2, "{result}");
    assert_eq!(methods[0]["id"], "configured-provider");
    assert!(methods[0].get("type").is_none());
    assert_eq!(methods[1]["id"], "starlings-setup");
    assert_eq!(methods[1]["type"], "terminal");
    assert_eq!(methods[1]["args"], json!(["setup"]));
    assert_eq!(
        methods[1]["_meta"]["terminal-auth"]["args"],
        json!(["setup"])
    );
    for method in ["configured-provider", "starlings-setup"] {
        let (done, _) = ready
            .call("authenticate", json!({"methodId": method}))
            .await;
        assert_eq!(done["result"], json!({}), "{done}");
    }
    let (unknown, _) = ready.call("authenticate", json!({"methodId": "sso"})).await;
    assert_eq!(unknown["error"]["code"], -32602);

    // No such provider is registered: only the terminal method is offered,
    // and sessions wait for it.
    let mut settings = session_config(|_| {});
    settings.provider = "not-set-up".into();
    let mut missing = client_with(settings, |_| Reply::Text("hi".into())).await;
    let result = missing.initialize().await;
    let methods = result["authMethods"].as_array().unwrap();
    assert_eq!(methods.len(), 1, "{result}");
    assert_eq!(methods[0]["id"], "starlings-setup");
    let cwd = missing.workspace.to_string_lossy().to_string();
    let (refused, _) = missing.call("session/new", json!({"cwd": cwd})).await;
    assert_eq!(refused["error"]["code"], -32000, "{refused}");
    let (refused, _) = missing
        .call("authenticate", json!({"methodId": "starlings-setup"}))
        .await;
    assert_eq!(refused["error"]["code"], -32000, "{refused}");
}

#[tokio::test]
async fn sessions_are_listed_resumed_and_forked() {
    let mut client = client(false, "standard", |call| {
        Reply::Text(format!("echo: {}", call.prompt))
    })
    .await;
    client.initialize().await;
    let session = client.new_session().await;
    let (response, _) = client
        .call(
            "session/prompt",
            prompt(&session, "remember the word heron"),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");

    let cwd = client.workspace.to_string_lossy().to_string();
    let (listed, _) = client.call("session/list", json!({"cwd": cwd})).await;
    let sessions = listed["result"]["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1, "{listed}");
    assert_eq!(sessions[0]["sessionId"], session.as_str());
    assert_eq!(sessions[0]["title"], "remember the word heron");
    assert_eq!(sessions[0]["cwd"], cwd.as_str());
    assert!(sessions[0]["updatedAt"]
        .as_str()
        .is_some_and(|at| !at.is_empty()));
    let (elsewhere, _) = client
        .call("session/list", json!({"cwd": "/somewhere/else"}))
        .await;
    assert_eq!(elsewhere["result"]["sessions"], json!([]));

    // Resume attaches without a replay.
    let (resumed, _) = client
        .call("session/resume", json!({"sessionId": session, "cwd": cwd}))
        .await;
    assert_eq!(
        resumed["result"]["modes"]["currentModeId"], "direct",
        "{resumed}"
    );
    let (response, seen) = client
        .call("session/prompt", prompt(&session, "and again"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(updates(&seen, "user_message_chunk").is_empty(), "{seen:#?}");
    assert_eq!(updates(&seen, "available_commands_update").len(), 1);

    // A fork is a new session that starts with the same conversation.
    let (forked, _) = client
        .call("session/fork", json!({"sessionId": session, "cwd": cwd}))
        .await;
    let fork = forked["result"]["sessionId"].as_str().unwrap().to_string();
    assert_ne!(fork, session, "{forked}");
    assert_eq!(forked["result"]["modes"]["currentModeId"], "direct");
    let (loaded, replay) = client
        .call("session/load", json!({"sessionId": fork, "cwd": cwd}))
        .await;
    assert!(loaded.get("error").is_none(), "{loaded}");
    assert!(
        text_of(&replay, "user_message_chunk").contains("remember the word heron"),
        "{replay:#?}"
    );
    let (response, _) = client
        .call("session/prompt", prompt(&fork, "only in the fork"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    let (_, replay) = client
        .call("session/load", json!({"sessionId": session, "cwd": cwd}))
        .await;
    assert!(
        !text_of(&replay, "user_message_chunk").contains("only in the fork"),
        "{replay:#?}"
    );

    for method in ["session/resume", "session/fork"] {
        let (refused, _) = client
            .call(method, json!({"sessionId": "not-a-thread", "cwd": "/"}))
            .await;
        assert_eq!(refused["error"]["code"], -32602, "{method}: {refused}");
    }
}

#[tokio::test]
async fn the_mode_is_switched_from_the_editor_and_dry_run_holds_changes() {
    let mut client = client(false, "standard", writing).await;
    let note = client.workspace.join("notes.txt");
    client.initialize().await;
    let cwd = client.workspace.to_string_lossy().to_string();
    let (created, _) = client.call("session/new", json!({"cwd": cwd})).await;
    let session = created["result"]["sessionId"].as_str().unwrap().to_string();
    let modes = &created["result"]["modes"];
    assert_eq!(modes["currentModeId"], "direct", "{created}");
    let ids: Vec<&str> = modes["availableModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mode| mode["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["direct", "auto", "orchestrate", "dry-run"]);
    assert_eq!(created["result"]["configOptions"][0]["id"], "mode");
    assert_eq!(
        created["result"]["configOptions"][0]["currentValue"],
        "direct"
    );

    let (set, seen) = client
        .call(
            "session/set_mode",
            json!({"sessionId": session, "modeId": "dry-run"}),
        )
        .await;
    assert_eq!(set["result"], json!({}), "{set}");
    let changed = updates(&seen, "current_mode_update");
    assert_eq!(changed.len(), 1, "{seen:#?}");
    assert_eq!(changed[0]["currentModeId"], "dry-run");
    assert_eq!(
        updates(&seen, "config_option_update")[0]["configOptions"][0]["currentValue"],
        "dry-run"
    );
    let (response, _) = client
        .call("session/prompt", prompt(&session, "write the note"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert!(!note.exists(), "a dry run wrote the file");

    let (set, _) = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "mode", "value": "direct"}),
        )
        .await;
    assert_eq!(
        set["result"]["configOptions"][0]["currentValue"], "direct",
        "{set}"
    );
    let (response, _) = client
        .call("session/prompt", prompt(&session, "write the note"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert!(note.exists());

    let (refused, _) = client
        .call(
            "session/set_mode",
            json!({"sessionId": session, "modeId": "yolo"}),
        )
        .await;
    assert_eq!(refused["error"]["code"], -32602);
    let (refused, _) = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session, "configId": "theme", "value": "dark"}),
        )
        .await;
    assert_eq!(refused["error"]["code"], -32602);
}

#[tokio::test]
async fn the_default_mode_comes_from_the_configuration() {
    let settings = session_config(|acp| acp.default_mode = Some("dry-run".into()));
    let mut client = client_with(settings, writing).await;
    client.initialize().await;
    let cwd = client.workspace.to_string_lossy().to_string();
    let (created, _) = client.call("session/new", json!({"cwd": cwd})).await;
    assert_eq!(
        created["result"]["modes"]["currentModeId"], "dry-run",
        "{created}"
    );
    let session = created["result"]["sessionId"].as_str().unwrap().to_string();
    let (response, _) = client
        .call("session/prompt", prompt(&session, "write the note"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert!(!client.workspace.join("notes.txt").exists());
}

#[tokio::test]
async fn the_model_is_switched_from_the_editor() {
    let mut client = client(false, "standard", |_| Reply::Text("hi".into())).await;
    client.initialize().await;
    let session = client.new_session().await;
    // A local model server needs no key, so the switch itself calls nothing.
    let (set, seen) = client
        .call(
            "session/set_model",
            json!({"sessionId": session, "modelId": "local:tiny-model"}),
        )
        .await;
    assert_eq!(set["result"], json!({}), "{set}");
    let options = updates(&seen, "config_option_update");
    assert_eq!(options.len(), 1, "{seen:#?}");
    let model = &options[0]["configOptions"][1];
    assert_eq!(model["id"], "model");
    assert_eq!(model["currentValue"], "tiny-model");
    assert_eq!(model["options"][0]["value"], "tiny-model");
    assert_eq!(
        client
            .kernel
            .agent_manager
            .get_agent_provider(session.parse().unwrap()),
        Some("local".to_string())
    );
    let cwd = client.workspace.to_string_lossy().to_string();
    let (resumed, _) = client
        .call("session/resume", json!({"sessionId": session, "cwd": cwd}))
        .await;
    assert_eq!(
        resumed["result"]["models"]["currentModelId"], "tiny-model",
        "{resumed}"
    );

    let (refused, _) = client
        .call(
            "session/set_model",
            json!({"sessionId": session, "modelId": "anthropic:claude-haiku-5-5 --save"}),
        )
        .await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    let (refused, _) = client
        .call(
            "session/set_model",
            json!({"sessionId": "nope", "modelId": "local:tiny-model"}),
        )
        .await;
    assert_eq!(refused["error"]["code"], -32602);
}

/// A 1x1 PNG.
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[tokio::test]
async fn images_in_a_prompt_reach_the_model() {
    let mut client = client(false, "standard", |_| Reply::Text("a pixel".into())).await;
    client.kernel.connector.set_capability_overrides(
        &common::PROVIDER.to_string(),
        kernel::connector::CapabilityOverrides {
            vision: Some(true),
            ..Default::default()
        },
    );
    client.initialize().await;
    let session = client.new_session().await;
    let (response, _) = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [
                {"type": "text", "text": "what is this?"},
                {"type": "image", "mimeType": "image/png", "data": PIXEL},
                {"type": "resource", "resource": {
                    "uri": "file:///shot.png", "mimeType": "image/png", "blob": PIXEL,
                }},
            ]}),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    let images = client.recorder.images.lock().unwrap().clone();
    assert_eq!(images.len(), 2, "{images:?}");
    assert!(
        images[0].starts_with("data:image/png;base64,"),
        "{images:?}"
    );
    let prompts = client.recorder.prompts.lock().unwrap().clone();
    assert!(!prompts.concat().contains("omitted"), "{prompts:?}");

    // Bytes that are not the declared type refuse the prompt.
    let (refused, _) = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [
                {"type": "text", "text": "and this?"},
                {"type": "image", "mimeType": "image/png", "data": "aGVsbG8="},
            ]}),
        )
        .await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
}

#[tokio::test]
async fn images_can_be_turned_off_in_the_configuration() {
    let mut client = client_with(session_config(|acp| acp.images = false), |_| {
        Reply::Text("ok".into())
    })
    .await;
    let result = client.initialize().await;
    assert_eq!(
        result["agentCapabilities"]["promptCapabilities"]["image"],
        false
    );
    let session = client.new_session().await;
    let (response, _) = client
        .call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [
                {"type": "text", "text": "what is this?"},
                {"type": "image", "mimeType": "image/png", "data": PIXEL},
            ]}),
        )
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert!(client.recorder.images.lock().unwrap().is_empty());
    let prompts = client.recorder.prompts.lock().unwrap().concat();
    assert!(
        prompts.contains("an image was attached and omitted"),
        "{prompts}"
    );
}

fn asking(call: &Call) -> Reply {
    match call.round() {
        0 => Reply::Tool(
            "ask_user",
            json!({"question": "Which colour?", "choices": ["red", "blue"]}),
        ),
        _ => Reply::Text(format!("answer: {}", call.tool_results.join(" | "))),
    }
}

#[tokio::test]
async fn a_question_is_a_permission_card_with_the_choices() {
    let mut client = client(false, "standard", asking).await;
    client.initialize().await;
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "pick a colour"))
        .await;
    let mut cards = Vec::new();
    let (response, seen) = client
        .until_response(id, |request| {
            assert_eq!(request["method"], "session/request_permission", "{request}");
            cards.push(request["params"].clone());
            Some(json!({"outcome": {"outcome": "selected", "optionId": "choice-1"}}))
        })
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert_eq!(cards.len(), 1, "{cards:#?}");
    assert_eq!(cards[0]["toolCall"]["title"], "Which colour?");
    let options: Vec<(&str, &str, &str)> = cards[0]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| {
            (
                option["optionId"].as_str().unwrap(),
                option["name"].as_str().unwrap(),
                option["kind"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        options,
        [
            ("choice-0", "red", "allow_once"),
            ("choice-1", "blue", "allow_once"),
            ("skip", "Skip", "reject_once"),
        ]
    );
    let answer = text_of(&seen, "agent_message_chunk");
    assert!(answer.contains("blue"), "{answer}");
}

#[tokio::test]
async fn a_client_with_forms_gets_the_question_as_an_elicitation() {
    let mut client = client(false, "standard", asking).await;
    let (initialized, _) = client
        .call(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {"elicitation": {"form": {}}}}),
        )
        .await;
    assert!(initialized.get("error").is_none(), "{initialized}");
    let session = client.new_session().await;
    let id = client
        .send("session/prompt", prompt(&session, "pick a colour"))
        .await;
    let mut forms = Vec::new();
    let (response, seen) = client
        .until_response(id, |request| {
            assert_eq!(request["method"], "elicitation/create", "{request}");
            forms.push(request["params"].clone());
            Some(json!({"action": "accept", "content": {"answer": "blue"}}))
        })
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert_eq!(forms.len(), 1, "{forms:#?}");
    assert_eq!(forms[0]["sessionId"], session.as_str());
    assert_eq!(forms[0]["mode"], "form");
    assert_eq!(forms[0]["message"], "Which colour?");
    assert_eq!(
        forms[0]["requestedSchema"]["properties"]["answer"]["enum"],
        json!(["red", "blue"])
    );
    assert!(text_of(&seen, "agent_message_chunk").contains("blue"));
}

#[tokio::test]
async fn questions_can_be_turned_off_in_the_configuration() {
    let mut client = client_with(session_config(|acp| acp.questions = false), asking).await;
    client.initialize().await;
    let session = client.new_session().await;
    // No request reaches the client; the turn goes on unanswered.
    let (response, _) = client
        .call("session/prompt", prompt(&session, "pick a colour"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
}

#[tokio::test]
async fn the_chat_commands_run_in_a_session() {
    let mut client = client(false, "standard", |call| {
        Reply::Text(format!("echo: {}", call.prompt))
    })
    .await;
    client.initialize().await;
    let session = client.new_session().await;
    let (response, seen) = client.call("session/prompt", prompt(&session, "/id")).await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    assert_eq!(text_of(&seen, "agent_message_chunk").trim(), session);
    let announced = updates(&seen, "available_commands_update");
    let names: Vec<&str> = announced[0]["availableCommands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["name"].as_str().unwrap())
        .collect();
    for name in [
        "help", "model", "retry", "compress", "memory", "mcp", "cost", "status", "id",
    ] {
        assert!(names.contains(&name), "{name} is missing from {names:?}");
    }
    for name in ["quit", "clear", "resume", "peripheral"] {
        assert!(!names.contains(&name), "{name} is offered: {names:?}");
    }
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "{names:?}");
    let model = announced[0]["availableCommands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "model")
        .unwrap();
    assert_eq!(model["input"]["hint"], "[PROVIDER:]MODEL [--save]");

    for (line, expected) in [
        ("/status", "workspace"),
        ("/help", "/model"),
        ("/mcp", "No MCP servers"),
        ("/clear", "not a session command"),
    ] {
        let (response, seen) = client.call("session/prompt", prompt(&session, line)).await;
        assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
        let shown = text_of(&seen, "agent_message_chunk");
        assert!(shown.contains(expected), "{line}: {shown}");
    }
    assert!(
        client.recorder.prompts.lock().unwrap().is_empty(),
        "a command reached the model"
    );

    // /retry takes the last exchange back and asks it again as this turn.
    let (response, _) = client
        .call("session/prompt", prompt(&session, "say it once"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    let (response, seen) = client
        .call("session/prompt", prompt(&session, "/retry"))
        .await;
    assert_eq!(response["result"]["stopReason"], "end_turn", "{response}");
    let shown = text_of(&seen, "agent_message_chunk");
    assert!(shown.contains("asking again"), "{shown}");
    assert!(shown.contains("echo: say it once"), "{shown}");
    assert_eq!(client.recorder.prompts.lock().unwrap().len(), 2);

    // Another slash prompt still goes to the agent.
    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/unknown thing"))
        .await;
    assert!(text_of(&seen, "agent_message_chunk").contains("echo: /unknown thing"));
}

#[tokio::test]
async fn the_chat_commands_can_be_turned_off_in_the_configuration() {
    let mut client = client_with(session_config(|acp| acp.chat_commands = false), |call| {
        Reply::Text(format!("echo: {}", call.prompt))
    })
    .await;
    client.initialize().await;
    let session = client.new_session().await;
    let (_, seen) = client
        .call("session/prompt", prompt(&session, "/status"))
        .await;
    assert!(text_of(&seen, "agent_message_chunk").contains("echo: /status"));
    let names = updates(&seen, "available_commands_update")[0]["availableCommands"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(names, 7);
}
