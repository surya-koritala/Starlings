//! The desktop's conversation client against a real server: the same
//! `DesktopClient` the Tauri commands call (`start_turn`,
//! `answer_server_request`, `interrupt_turn`), with a scripted in-process
//! model. The Svelte view on top of it is tested in `crates/tauri-app/ui`.

#[allow(dead_code)]
#[path = "../../harness/tests/suite/common.rs"]
mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::{kernel_at, main_config, main_phase, register, step_done, Call, Reply};
use harness_server::{ConversationHub, HubConfig};
use kernel::syscall_server::SyscallServer;
use serde_json::json;
use starlings_sdk::{
    ServerRequest, ServerRequestAnswer, ServerRequestBody, StopReason, TurnItem, TurnMode,
    TurnOutcome,
};
use tauri_app::DesktopClient;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

struct Desktop {
    client: Arc<DesktopClient>,
    agent: String,
    workspace: PathBuf,
    _dir: tempfile::TempDir,
}

async fn desktop(
    profile: &str,
    script: impl Fn(&Call) -> Reply + Send + Sync + 'static,
) -> Desktop {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let kernel = kernel_at(&dir.path().join("data"));
    register(&kernel, script);
    ConversationHub::install(
        &kernel,
        HubConfig {
            default_provider: common::PROVIDER.into(),
            ..HubConfig::default()
        },
    );
    let agent = kernel
        .create_agent_full(kernel::AgentConfig {
            permission_profile: profile.into(),
            ..main_config(workspace.clone())
        })
        .await
        .unwrap()
        .id
        .to_string();
    let server = SyscallServer::bind(Arc::clone(&kernel), "127.0.0.1:0")
        .await
        .unwrap();
    let address = server.local_addr().unwrap().to_string();
    tokio::spawn(server.serve());
    let client = Arc::new(DesktopClient::connect(&address, None).await.unwrap());
    Desktop {
        client,
        agent,
        workspace,
        _dir: dir,
    }
}

type Turn = JoinHandle<Result<TurnOutcome, starlings_sdk::SdkError>>;

impl Desktop {
    /// Start a turn as `start_turn` does; its items arrive on the receiver.
    fn start(
        &self,
        turn_id: &str,
        input: &str,
        mode: TurnMode,
    ) -> (Turn, mpsc::UnboundedReceiver<TurnItem>) {
        let (sender, items) = mpsc::unbounded_channel();
        let client = Arc::clone(&self.client);
        let (agent, turn_id, input) = (self.agent.clone(), turn_id.to_string(), input.to_string());
        let turn = tokio::spawn(async move {
            client
                .run_turn(agent, turn_id, input, mode, move |item| {
                    let _ = sender.send(item.clone());
                })
                .await
        });
        (turn, items)
    }
}

/// Read items until a server request arrives.
async fn next_request(items: &mut mpsc::UnboundedReceiver<TurnItem>) -> ServerRequest {
    loop {
        let item = tokio::time::timeout(Duration::from_secs(30), items.recv())
            .await
            .expect("the turn stalled")
            .expect("the turn ended without asking");
        if let TurnItem::ServerRequest { request } = item {
            return request;
        }
    }
}

async fn finish(turn: Turn) -> TurnOutcome {
    tokio::time::timeout(Duration::from_secs(30), turn)
        .await
        .expect("the turn did not end")
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn the_desktop_client_forwards_a_tool_approval_and_answers_it_while_the_turn_waits() {
    let desktop = desktop("elevated", |call| match call.round() {
        0 => Reply::Tool("delete_file", json!({"path": "victim.txt"})),
        _ => Reply::Text(format!("result: {}", call.tool_results.join(" | "))),
    })
    .await;
    let victim = desktop.workspace.join("victim.txt");
    std::fs::write(&victim, "precious").unwrap();
    let (turn, mut items) = desktop.start("turn-1", "clean up", TurnMode::Direct);
    let request = next_request(&mut items).await;
    let ServerRequestBody::ToolApproval { tool, .. } = &request.body else {
        panic!("not a tool approval: {request:?}");
    };
    assert_eq!(tool, "delete_file");
    assert_eq!(request.thread_id, desktop.agent);
    assert!(victim.exists(), "nothing runs before the answer");
    // `get_thread` shows the waiting request, as after a reconnect.
    let thread = desktop.client.thread(desktop.agent.clone()).await.unwrap();
    assert_eq!(thread.pending_requests.len(), 1);

    let resolution = desktop
        .client
        .answer_server_request(
            request.thread_id.clone(),
            request.request_id.clone(),
            ServerRequestAnswer::Approve,
        )
        .await
        .unwrap();
    assert_eq!(resolution, "approved");
    let outcome = finish(turn).await;
    assert_eq!(outcome.stop_reason, StopReason::Completed);
    assert!(outcome.content.contains("deleted"), "{}", outcome.content);
    assert!(!victim.exists());
    let mut rest = Vec::new();
    while let Ok(item) = items.try_recv() {
        rest.push(item);
    }
    assert!(rest.iter().any(|item| matches!(
        item,
        TurnItem::ServerRequestResolved { resolution, .. } if resolution == "approved"
    )));
    assert!(matches!(rest.last(), Some(TurnItem::TurnCompleted { .. })));
}

fn note_script(call: &Call) -> Reply {
    let steps = json!([
        {"id": "s1", "title": "write the note", "detail": "write notes.txt", "role": "writer",
         "tools": ["write_file"], "changing": true},
    ]);
    if let Some(reply) = main_phase(call, "full", steps) {
        return reply;
    }
    match (call.phase.as_str(), call.round()) {
        ("step s1", 0) => Reply::Tool(
            "write_file",
            json!({"path": "notes.txt", "content": "hello"}),
        ),
        ("step s1", _) => step_done("wrote the note"),
        _ => Reply::Text("plain answer".into()),
    }
}

#[tokio::test]
async fn the_desktop_client_decides_a_plan_and_interrupts_a_turn() {
    let desktop = desktop("standard", note_script).await;
    let note = desktop.workspace.join("notes.txt");
    let (turn, mut items) = desktop.start("turn-1", "add a note", TurnMode::Orchestrate);
    let request = next_request(&mut items).await;
    assert!(
        matches!(
            request.body,
            ServerRequestBody::PlanApproval {
                plan_version: 1,
                ..
            }
        ),
        "{request:?}"
    );
    assert!(
        !note.exists(),
        "nothing changes before the plan is approved"
    );
    desktop
        .client
        .answer_server_request(
            request.thread_id.clone(),
            request.request_id.clone(),
            ServerRequestAnswer::Approve,
        )
        .await
        .unwrap();
    assert_eq!(finish(turn).await.stop_reason, StopReason::Completed);
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "hello");
    let files = desktop
        .client
        .thread_files(desktop.agent.clone())
        .await
        .unwrap();
    assert!(files.iter().any(|file| file.name == "plan.md"), "{files:?}");

    let slow = self::desktop("standard", |_| {
        Reply::After(
            Duration::from_secs(60),
            Box::new(Reply::Text("late".into())),
        )
    })
    .await;
    let (turn, mut items) = slow.start("turn-slow", "take your time", TurnMode::Direct);
    while !matches!(items.recv().await, Some(TurnItem::TurnStarted { .. })) {}
    assert!(slow
        .client
        .interrupt_turn(slow.agent.clone(), "turn-slow")
        .await
        .unwrap());
    assert_eq!(finish(turn).await.stop_reason, StopReason::Interrupted);
}
