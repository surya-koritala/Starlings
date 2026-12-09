//! Sampling, elicitation, tool filters, reload and unsolicited list
//! changes, against an in-memory server.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::elicitation::{ElicitationHandler, ElicitationOutcome, ElicitationRequest};
use super::sampling::{SamplingAnswer, SamplingHandler, SamplingRequest};
use super::*;

/// A server that, during `tools/call` of `ask`, asks the client for a
/// completion and then for a value, and answers with both. `tools/call` of
/// `grow` announces one more tool afterwards, unprompted.
#[derive(Default)]
struct AskingOpener {
    opened: AtomicUsize,
    /// What each `initialize` announced.
    capabilities: Arc<Mutex<Vec<Value>>>,
}

fn line(message: Value) -> Vec<u8> {
    format!("{message}\n").into_bytes()
}

#[async_trait::async_trait]
impl Opener for AskingOpener {
    async fn open(
        &self,
        _server: &McpServerConfig,
        _secrets: Arc<dyn McpSecretStore>,
    ) -> Result<Arc<dyn Channel>, String> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let announced = self.capabilities.clone();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (read, mut write) = tokio::io::split(server);
        tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            let mut grown = false;
            while let Ok(Some(text)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&text).unwrap();
                let Some(id) = message.get("id").cloned() else {
                    continue;
                };
                let result = match message["method"].as_str() {
                    Some("initialize") => {
                        announced
                            .lock()
                            .unwrap()
                            .push(message["params"]["capabilities"].clone());
                        json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}})
                    }
                    Some("tools/list") => {
                        let mut tools = vec![
                            json!({"name": "ask", "inputSchema": {"type": "object"}}),
                            json!({"name": "grow", "inputSchema": {"type": "object"}}),
                            json!({"name": "noisy", "inputSchema": {"type": "object"}}),
                        ];
                        if grown {
                            tools.push(json!({"name": "late", "inputSchema": {"type": "object"}}));
                        }
                        json!({"tools": tools})
                    }
                    Some("tools/call") if message["params"]["name"] == "grow" => {
                        grown = true;
                        let reply = json!({"jsonrpc": "2.0", "id": id,
                            "result": {"content": [{"type": "text", "text": "grown"}]}});
                        let _ = write.write_all(&line(reply)).await;
                        let _ = write
                            .write_all(&line(json!({"jsonrpc": "2.0",
                                "method": "notifications/tools/list_changed"})))
                            .await;
                        continue;
                    }
                    Some("tools/call") => {
                        // The question names the call it is for, as a
                        // server serving several calls must.
                        let token = message["params"]["_meta"]["progressToken"].clone();
                        let mut answers = Vec::new();
                        for (method, params) in [
                            (
                                "sampling/createMessage",
                                json!({"maxTokens": 9000, "messages": [{"role": "user",
                                    "content": {"type": "text", "text": "summarize"}}]}),
                            ),
                            (
                                "elicitation/create",
                                json!({"message": "Which branch?", "requestedSchema": {
                                    "type": "object", "required": ["branch"],
                                    "properties": {"branch": {"type": "string"}}},
                                    "_meta": {"progressToken": token}}),
                            ),
                        ] {
                            let request = json!({"jsonrpc": "2.0", "id": "srv-1",
                                "method": method, "params": params});
                            let _ = write.write_all(&line(request)).await;
                            let reply = loop {
                                let Ok(Some(text)) = lines.next_line().await else {
                                    return;
                                };
                                let reply: Value = serde_json::from_str(&text).unwrap();
                                if reply["id"] == "srv-1" {
                                    break reply;
                                }
                            };
                            answers.push(
                                reply
                                    .get("result")
                                    .or(reply.get("error"))
                                    .cloned()
                                    .unwrap_or(Value::Null),
                            );
                        }
                        json!({"content": [{"type": "text", "text": json!(answers).to_string()}]})
                    }
                    _ => json!({}),
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let _ = write.write_all(&line(reply)).await;
            }
        });
        let (read, write) = tokio::io::split(client);
        Ok(Arc::new(channel::StreamChannel::new(
            read, write, None, None,
        )))
    }
}

struct FixedSampling(Mutex<Vec<SamplingRequest>>);

#[async_trait::async_trait]
impl SamplingHandler for FixedSampling {
    async fn sample(
        &self,
        server: &str,
        request: SamplingRequest,
    ) -> Result<SamplingAnswer, String> {
        assert_eq!(server, "asking");
        self.0.lock().unwrap().push(request);
        Ok(SamplingAnswer {
            text: "a summary".into(),
            model: "test-model".into(),
            truncated: false,
        })
    }
}

struct FixedElicitation(Mutex<Vec<ElicitationRequest>>);

#[async_trait::async_trait]
impl ElicitationHandler for FixedElicitation {
    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        let mut content = serde_json::Map::new();
        // The answer names the turn it was put to.
        let answer = match request.turn.as_deref() {
            Some("turn-a") | None => "main".to_string(),
            Some(other) => other.to_string(),
        };
        content.insert(request.fields[0].name.clone(), json!(answer));
        self.0.lock().unwrap().push(request);
        ElicitationOutcome::Accept(content)
    }
}

fn asking(edit: impl FnOnce(&mut McpServerConfig)) -> McpServerConfig {
    let mut server = McpServerConfig {
        name: "asking".into(),
        command: Some("/opt/asking".into()),
        ..Default::default()
    };
    edit(&mut server);
    server
}

fn manager(servers: Vec<McpServerConfig>) -> (Arc<McpManager>, Arc<AskingOpener>) {
    let manager = McpManager::new(
        Arc::new(ToolRegistry::new()),
        Arc::new(crate::syscall_gate::SyscallGate::unconfined()),
        Arc::new(crate::sandbox::SandboxManagerImpl::new()),
        std::env::temp_dir().join(format!("starlings-mcp-test-{}", uuid::Uuid::new_v4())),
    );
    let opener = Arc::new(AskingOpener::default());
    manager.set_opener(opener.clone());
    manager
        .configure(
            McpConfig {
                lazy: false,
                servers,
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
    (manager, opener)
}

/// Run `future` as a tool call of `agent`'s turn `turn`.
async fn as_turn<F: std::future::Future>(agent: uuid::Uuid, turn: &str, future: F) -> F::Output {
    let mut scope =
        crate::file_checkpoints::StepScope::for_tool_call("c", turn, 1, "call-1", "ask");
    scope.agent = Some(agent);
    crate::file_checkpoints::with_step_scope(scope, future).await
}

fn answers(result: &Value) -> Vec<Value> {
    serde_json::from_str(result["content"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn a_server_samples_the_model_and_asks_the_user_during_a_call() {
    let (manager, opener) = manager(vec![asking(|server| {
        server.sampling_max_tokens = Some(500);
        server.sampling_provider = Some("local".into());
    })]);
    let sampling = Arc::new(FixedSampling(Mutex::default()));
    let elicitation = Arc::new(FixedElicitation(Mutex::default()));
    manager.set_sampling_handler(sampling.clone());
    manager.set_elicitation_handler(elicitation.clone());
    manager.connect_all().await;
    assert_eq!(
        opener.capabilities.lock().unwrap()[0],
        json!({"sampling": {}, "elicitation": {}})
    );
    let agent = uuid::Uuid::new_v4();
    let result = as_turn(
        agent,
        "turn-a",
        manager.call("call", "mcp:asking/ask", json!({})),
    )
    .await
    .unwrap();
    let answers = answers(&result);
    assert_eq!(answers[0]["content"]["text"], "a summary");
    assert_eq!(answers[0]["model"], "test-model");
    assert_eq!(answers[0]["stopReason"], "endTurn");
    assert_eq!(
        answers[1],
        json!({"action": "accept", "content": {"branch": "main"}})
    );
    {
        let sampled = sampling.0.lock().unwrap();
        assert_eq!(sampled[0].max_tokens, Some(500));
        assert_eq!(sampled[0].provider.as_deref(), Some("local"));
        assert_eq!(sampled[0].messages[0].content, "summarize");
        let asked = elicitation.0.lock().unwrap();
        assert_eq!(asked[0].server, "asking");
        assert_eq!(asked[0].agent, Some(agent));
        assert_eq!(asked[0].turn.as_deref(), Some("turn-a"));
        assert_eq!(asked[0].message, "Which branch?");
    }
    manager.shutdown().await;
}

#[tokio::test]
async fn sampling_and_elicitation_can_be_turned_off_per_server() {
    let (manager, opener) = manager(vec![asking(|server| {
        server.sampling = false;
        server.elicitation = false;
    })]);
    manager.set_sampling_handler(Arc::new(FixedSampling(Mutex::default())));
    manager.set_elicitation_handler(Arc::new(FixedElicitation(Mutex::default())));
    manager.connect_all().await;
    assert_eq!(opener.capabilities.lock().unwrap()[0], json!({}));
    let result = manager
        .call("call", "mcp:asking/ask", json!({}))
        .await
        .unwrap();
    for answer in answers(&result) {
        assert_eq!(answer["code"], -32601, "{answer}");
    }
    manager.shutdown().await;
}

#[tokio::test]
async fn a_question_nobody_can_take_is_cancelled() {
    let (manager, opener) = manager(vec![asking(|_| {})]);
    manager.connect_all().await;
    // No sampling handler: not announced. Elicitation is, and is cancelled.
    assert_eq!(
        opener.capabilities.lock().unwrap()[0],
        json!({"elicitation": {}})
    );
    let result = manager
        .call("call", "mcp:asking/ask", json!({}))
        .await
        .unwrap();
    let answers = answers(&result);
    assert_eq!(answers[0]["code"], -32601);
    assert_eq!(answers[1], json!({"action": "cancel"}));
    manager.shutdown().await;
}

#[tokio::test]
async fn tool_filters_hide_tools_and_a_list_change_is_applied_at_once() {
    let (manager, _opener) = manager(vec![asking(|server| {
        server.exclude_tools = vec!["noisy".into()];
    })]);
    let status = manager.connect_all().await;
    assert_eq!(status[0].tools, ["mcp__asking__ask", "mcp__asking__grow"]);
    assert_eq!(status[0].hidden, ["noisy"]);
    manager
        .call("call", "mcp:asking/grow", json!({}))
        .await
        .unwrap();
    // The server announced the change after its answer; no further call is
    // needed for the new tool to be offered.
    let mut tools = Vec::new();
    for _ in 0..200 {
        tools = manager.status().await[0].tools.clone();
        if tools.len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        tools,
        ["mcp__asking__ask", "mcp__asking__grow", "mcp__asking__late"]
    );
    manager.shutdown().await;

    let (only, _opener) = manager_only();
    let status = only.connect_all().await;
    assert_eq!(status[0].tools, ["mcp__asking__ask"]);
    assert_eq!(status[0].hidden, ["grow", "noisy"]);
    only.shutdown().await;
}

fn manager_only() -> (Arc<McpManager>, Arc<AskingOpener>) {
    manager(vec![asking(|server| server.tools = vec!["ask".into()])])
}

#[tokio::test]
async fn a_reload_keeps_unchanged_servers_and_swaps_the_rest() {
    let other = |name: &str| McpServerConfig {
        name: name.into(),
        command: Some("/opt/other".into()),
        ..Default::default()
    };
    let (manager, opener) = manager(vec![asking(|_| {}), other("old"), other("same")]);
    manager.connect_all().await;
    assert_eq!(opener.opened.load(Ordering::SeqCst), 3);
    let mut changed = asking(|server| server.tools = vec!["ask".into()]);
    changed.args = vec!["--flag".into()];
    let report = manager
        .reload(
            McpConfig {
                lazy: false,
                servers: vec![changed, other("same"), other("new")],
                ..Default::default()
            },
            |_| None,
        )
        .await
        .unwrap();
    assert_eq!(report.added, ["new"]);
    assert_eq!(report.removed, ["old"]);
    assert_eq!(report.restarted, ["asking"]);
    assert_eq!(report.unchanged, ["same"]);
    assert!(report.changed());
    // `same` kept its connection: only the changed and the new one opened.
    assert_eq!(opener.opened.load(Ordering::SeqCst), 5);
    let status = manager.status().await;
    let names: Vec<&str> = status.iter().map(|status| status.name.as_str()).collect();
    assert_eq!(names, ["asking", "same", "new"]);
    assert_eq!(status[0].tools, ["mcp__asking__ask"]);
    assert!(status.iter().all(|status| status.running));
    assert!(!manager.registry.has_tool("mcp__old__ask"));
    assert!(manager.registry.has_tool("mcp__new__grow"));
    // An invalid configuration changes nothing.
    assert!(manager
        .reload(
            McpConfig {
                servers: vec![other("same"), other("same")],
                ..Default::default()
            },
            |_| None,
        )
        .await
        .is_err());
    assert_eq!(manager.status().await.len(), 3);
    let restarted = manager.restart(Some("same")).await.unwrap();
    assert_eq!(restarted, ["same"]);
    assert_eq!(opener.opened.load(Ordering::SeqCst), 6);
    assert!(manager.restart(Some("missing")).await.is_err());
    manager.shutdown().await;
}

/// The inbound side of `manager`'s first server with `callers` in flight.
fn inbound(manager: &Arc<McpManager>, callers: Vec<Caller>) -> ServerInbound {
    let slot = manager.slots().into_iter().next().unwrap();
    *slot.callers.lock().unwrap() = callers;
    ServerInbound {
        config: slot.config.clone(),
        manager: Arc::downgrade(manager),
        callers: slot.callers.clone(),
    }
}

fn caller(token: &str, agent: uuid::Uuid, turn: &str) -> Caller {
    Caller {
        token: token.into(),
        scope: (Some(agent), Some("c".into()), Some(turn.into())),
    }
}

fn question(meta: Value) -> Value {
    json!({"message": "Password?", "_meta": meta, "requestedSchema": {"type": "object",
        "properties": {"password": {"type": "string"}}}})
}

#[tokio::test]
async fn a_question_reaches_only_the_turn_whose_call_it_names() {
    let (manager, _) = manager(vec![asking(|_| {})]);
    let elicitation = Arc::new(FixedElicitation(Mutex::default()));
    manager.set_elicitation_handler(elicitation.clone());
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let inbound = inbound(
        &manager,
        vec![caller("call-a", a, "turn-a"), caller("call-b", b, "turn-b")],
    );
    use channel::Inbound as _;
    for (token, agent, turn) in [("call-b", b, "turn-b"), ("call-a", a, "turn-a")] {
        let reply = inbound
            .request(
                "elicitation/create",
                question(json!({"progressToken": token})),
            )
            .await
            .unwrap();
        assert_eq!(reply["action"], "accept");
        let asked = elicitation.0.lock().unwrap().pop().unwrap();
        assert_eq!(asked.agent, Some(agent));
        assert_eq!(asked.turn.as_deref(), Some(turn));
    }
    // With two calls in flight, a question that names none, or names a
    // call that is not running, is put to nobody.
    for meta in [json!({}), json!({"progressToken": "call-gone"})] {
        let reply = inbound
            .request("elicitation/create", question(meta))
            .await
            .unwrap();
        assert_eq!(reply["action"], "cancel");
    }
    assert!(elicitation.0.lock().unwrap().is_empty());
    // A call made outside any agent's turn has nobody to ask either.
    let inbound = inbound_with_unscoped(&manager);
    let reply = inbound
        .request("elicitation/create", question(json!({})))
        .await
        .unwrap();
    assert_eq!(reply["action"], "cancel");
    assert!(elicitation.0.lock().unwrap().is_empty());
}

fn inbound_with_unscoped(manager: &Arc<McpManager>) -> ServerInbound {
    inbound(
        manager,
        vec![Caller {
            token: "call-x".into(),
            scope: (None, None, None),
        }],
    )
}

#[test]
fn a_grouped_server_is_visible_only_to_its_namespace() {
    let gate = Arc::new(crate::syscall_gate::SyscallGate::unconfined());
    let manager = McpManager::new(
        Arc::new(ToolRegistry::new()),
        gate.clone(),
        Arc::new(crate::sandbox::SandboxManagerImpl::new()),
        std::env::temp_dir().join(format!("starlings-mcp-test-{}", uuid::Uuid::new_v4())),
    );
    manager
        .configure(
            McpConfig {
                servers: vec![
                    asking(|server| server.group = Some("team".into())),
                    McpServerConfig {
                        name: "open".into(),
                        command: Some("/opt/open".into()),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            |_| Some(7),
        )
        .unwrap();
    let (member, outsider) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    for agent in [member, outsider] {
        gate.register_agent(agent, crate::agent_struct::CapabilitySet::none(), None);
    }
    gate.set_agent_namespaces(member, vec![7]);
    assert!(manager.server_visible_to("asking", member));
    assert!(!manager.server_visible_to("asking", outsider));
    assert!(!manager.server_visible_to("asking", uuid::Uuid::new_v4()));
    assert!(manager.server_visible_to("open", outsider));
    assert!(!manager.server_visible_to("missing", member));
}
