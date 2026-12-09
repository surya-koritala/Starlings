//! Each platform against a local mock of its API: pairing, an allow-list
//! refusal, a streamed reply, an approval refused when a non-owner presses
//! the button, and the owner's approval running the call once.

#[allow(dead_code)]
#[path = "../../harness/tests/suite/common.rs"]
mod common;
mod support;

use std::sync::atomic::Ordering;

use chrono::Utc;
use common::{Call, Reply};
use gateway::state::State;
use serde_json::json;
use support::{rig, settings, wait, DiscordMock, EmailMock, Mock, Rig, SlackMock, TelegramMock};

/// Deletes `victim.txt` (a call that needs approval), then reports.
fn deleting(call: &Call) -> Reply {
    match call.round() {
        0 => Reply::Tool("delete_file", json!({"path": "victim.txt"})),
        _ => Reply::Text(format!("done: {}", call.tool_results.join(" | "))),
    }
}

fn thread_workspace(rig: &Rig) -> std::path::PathBuf {
    let state = State::load(&gateway::state::path(&rig.data)).unwrap();
    assert_eq!(state.threads.len(), 1, "{state:?}");
    let thread = state.threads.values().next().unwrap().parse().unwrap();
    rig.kernel
        .sandbox_manager
        .workspace_dir_for_agent(thread)
        .unwrap()
}

/// The same conversation on every platform with buttons.
async fn scenario(mock: &dyn Mock, owner: &str, member: &str, stranger: &str) {
    let rig = rig(mock.platform(), settings(mock.name(), member), deleting).await;
    let name = mock.name();

    // Before pairing nobody can talk to it.
    mock.message(stranger, "hello").await;
    wait(mock, "the not-paired note", 1, |out| {
        out.text.contains("not paired yet")
    })
    .await;

    // Pairing with a one-time code.
    let state = gateway::state::path(&rig.data);
    let code = State::update(&state, |state| state.issue_code(name, Utc::now())).unwrap();
    mock.message(owner, "/pair WRNG-CODE").await;
    wait(mock, "the wrong-code note", 1, |out| {
        out.text.contains("not right")
    })
    .await;
    mock.message(owner, &format!("/pair {code}")).await;
    wait(mock, "the paired note", 1, |out| {
        out.text.starts_with("Paired")
    })
    .await;
    assert_eq!(
        State::load(&state)
            .unwrap()
            .owners
            .get(name)
            .map(String::as_str),
        Some(owner)
    );

    // Someone not on the allow-list is refused and starts nothing.
    mock.message(stranger, "delete everything").await;
    wait(mock, "the allow-list refusal", 1, |out| {
        out.text.contains("allow-list")
    })
    .await;
    assert!(State::load(&state).unwrap().threads.is_empty());
    assert!(rig.recorder.prompts.lock().unwrap().is_empty());

    // The owner asks; the call waits for approval with two buttons.
    mock.message(owner, "clean up").await;
    let approval = wait(mock, "the approval request", 1, |out| {
        out.text.starts_with("Approval needed")
    })
    .await;
    assert!(
        approval.text.contains("delete_file") && approval.text.contains("victim.txt"),
        "{approval:?}"
    );
    let approve = approval
        .buttons
        .iter()
        .find(|data| data.starts_with("approve:"))
        .unwrap()
        .clone();
    assert!(approval
        .buttons
        .iter()
        .any(|data| data.starts_with("deny:")));
    let victim = thread_workspace(&rig).join("victim.txt");
    std::fs::write(&victim, "precious").unwrap();

    // An allowed member and a stranger press Approve: both refused by the
    // hub's answer rule, and nothing runs.
    mock.press(member, &approve).await;
    wait(mock, "the member's refusal", 1, |out| {
        out.text.contains("Only the paired owner")
    })
    .await;
    mock.press(stranger, &approve).await;
    wait(mock, "the stranger's refusal", 2, |out| {
        out.text.contains("Only the paired owner")
    })
    .await;
    assert!(victim.exists(), "a non-owner's approval ran the call");

    // The owner approves: the call runs once and the answer arrives.
    mock.press(owner, &approve).await;
    let done = wait(mock, "the answer", 1, |out| out.text.starts_with("done:")).await;
    assert!(!victim.exists(), "the approved call did not run");
    assert!(
        done.edit,
        "the answer is an edit of the streamed message: {done:?}"
    );
    let outbox = mock.outbox().await;
    // Streaming: a placeholder first, then edits of that message.
    assert!(
        outbox.iter().any(|out| out.text == "…" && !out.edit),
        "{outbox:#?}"
    );
    wait(mock, "the approval marked approved", 1, |out| {
        out.edit && out.text.ends_with("→ approved")
    })
    .await;
    // A pressed button of a finished request is refused.
    mock.press(owner, &approve).await;
    wait(mock, "the stale-button note", 1, |out| {
        out.text.contains("no longer waiting")
    })
    .await;
    rig.task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn telegram_pairs_refuses_strangers_streams_and_takes_only_the_owners_approval() {
    let mock = TelegramMock::start().await;
    scenario(&mock, "100", "200", "300").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn discord_pairs_refuses_strangers_streams_and_takes_only_the_owners_approval() {
    let mock = DiscordMock::start().await;
    scenario(&mock, "100", "200", "300").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn slack_pairs_refuses_strangers_streams_and_takes_only_the_owners_approval() {
    let mock = SlackMock::start().await;
    scenario(&mock, "U100", "U200", "U300").await;
    // Every envelope (five messages, four presses) was acknowledged.
    assert!(
        mock.acks.load(Ordering::SeqCst) == 9,
        "{}",
        mock.acks.load(Ordering::SeqCst)
    );
}

/// Mail has no buttons and cannot be edited: approvals are typed and must
/// repeat a one-time token, and unauthenticated mail is ignored.
#[tokio::test(flavor = "multi_thread")]
async fn email_pairs_and_takes_only_the_owners_typed_approval_with_its_token() {
    let (owner, member, stranger) = ("owner@test", "member@test", "stranger@test");
    let mock = EmailMock::start(&[member]).await;
    let mut config = settings("email", member);
    config.email = Some(mock.config.clone());
    let rig = rig(mock.platform(), config, deleting).await;
    let state = gateway::state::path(&rig.data);

    mock.message(stranger, "hello").await;
    wait(&mock, "the not-paired note", 1, |out| {
        out.text.contains("not paired yet")
    })
    .await;
    let code = State::update(&state, |state| state.issue_code("email", Utc::now())).unwrap();
    // A forged sender (the receiving server did not authenticate it) cannot
    // pair; the authenticated wrong code after it shows it was passed over.
    mock.deliver(owner, &format!("/pair {code}"), false);
    mock.message(owner, "/pair WRNG-CODE").await;
    wait(&mock, "the wrong-code note", 1, |out| {
        out.text.contains("not right")
    })
    .await;
    assert!(State::load(&state).unwrap().owners.is_empty());
    mock.message(owner, &format!("/pair {code}")).await;
    wait(&mock, "the paired note", 1, |out| {
        out.text.starts_with("Paired")
    })
    .await;
    mock.message(stranger, "anyone there?").await;
    wait(&mock, "the allow-list refusal", 1, |out| {
        out.text.contains("allow-list")
    })
    .await;

    mock.message(owner, "clean up").await;
    let approval = wait(&mock, "the approval request", 1, |out| {
        out.text.starts_with("Approval needed")
    })
    .await;
    let token = approval
        .text
        .split("approve ")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap()
        .to_string();
    let victim = thread_workspace(&rig).join("victim.txt");
    std::fs::write(&victim, "precious").unwrap();
    // Forged approval, and one without the token: neither is accepted.
    mock.deliver(owner, &format!("approve {token}"), false);
    mock.message(owner, "approve").await;
    wait(&mock, "the token hint", 1, |out| {
        out.text.contains("Approval waiting")
    })
    .await;
    assert!(victim.exists());
    mock.message(owner, &format!("approve {token}")).await;
    let done = wait(&mock, "the answer", 1, |out| out.text.starts_with("done:")).await;
    assert!(!done.edit);
    assert!(!victim.exists());
    // No placeholder: mail is sent once the answer is complete.
    assert!(!mock.outbox().await.iter().any(|out| out.text == "…"));
    rig.task.abort();
}

/// Attachments become files in the thread's workspace, named safely.
#[tokio::test(flavor = "multi_thread")]
async fn an_attachment_is_saved_in_the_threads_workspace() {
    let mock = EmailMock::start(&[]).await;
    let mut config = settings("email", "nobody@test");
    config.email = Some(mock.config.clone());
    let rig = rig(mock.platform(), config, |call: &Call| {
        Reply::Text(format!("seen: {}", call.prompt))
    })
    .await;
    State::update(&gateway::state::path(&rig.data), |state| {
        state.owners.insert("email".into(), "owner@test".into())
    })
    .unwrap();
    rig.gateway
        .handle(
            "email",
            gateway::platform::Inbound::Message {
                chat: "owner@test".into(),
                user: "owner@test".into(),
                text: "what is in it?".into(),
                attachments: vec![gateway::platform::Attachment {
                    name: "../../notes.txt".into(),
                    bytes: b"hello".to_vec(),
                }],
            },
        )
        .await;
    let answer = wait(&mock, "the answer", 1, |out| out.text.starts_with("seen:")).await;
    assert!(
        answer.text.contains("attachments/notes.txt (5 bytes)"),
        "{answer:?}"
    );
    let saved = thread_workspace(&rig).join("attachments").join("notes.txt");
    assert_eq!(std::fs::read(saved).unwrap(), b"hello");
    rig.task.abort();
}

/// A voice note is transcribed for the agent and the answer comes back as
/// written text and as audio (`[voice] auto_tts = "voice_only"`).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_voice_note_is_transcribed_and_answered_with_audio() {
    use wiremock::matchers::path;
    let mock = TelegramMock::start().await;
    wiremock::Mock::given(path("/botTOKEN/getFile"))
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "result": {"file_path": "voice/v1.oga"}})),
        )
        .mount(&mock.server)
        .await;
    wiremock::Mock::given(path("/file/botTOKEN/voice/v1.oga"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(b"OggS".to_vec()))
        .mount(&mock.server)
        .await;
    wiremock::Mock::given(path("/botTOKEN/sendAudio"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": {}})),
        )
        .mount(&mock.server)
        .await;
    let rig = rig(
        mock.platform(),
        support::settings("telegram", "0"),
        |call: &Call| Reply::Text(format!("heard: {}", call.prompt)),
    )
    .await;
    State::update(&gateway::state::path(&rig.data), |state| {
        state.owners.insert("telegram".into(), "42".into())
    })
    .unwrap();
    let drivers = rig.kernel.resource_broker.drivers();
    let mut settings = (*drivers.settings()).clone();
    let command = |name: &str, kind: &str, stt: &[&str], tts: &[&str]| {
        let strings = |parts: &[&str]| parts.iter().map(|part| part.to_string()).collect();
        (
            name.to_string(),
            kernel::drivers::sound::ProviderSettings {
                kind: Some(kind.into()),
                stt_command: strings(stt),
                tts_command: strings(tts),
                ..Default::default()
            },
        )
    };
    settings.voice.providers.extend([
        command(
            "ears",
            "command",
            &["sh", "-c", "echo turn on the lights"],
            &[],
        ),
        command(
            "mouth",
            "command",
            &[],
            &["sh", "-c", "printf SPOKEN > \"$1\"", "sh", "{output}"],
        ),
    ]);
    settings.voice.stt.provider = Some("ears".into());
    settings.voice.tts.provider = Some("mouth".into());
    drivers.configure(settings);
    mock.push_message(
        json!({"message": {"message_id": 1, "chat": {"id": mock.chat, "type": "private"},
        "from": {"id": 42, "is_bot": false}, "voice": {"file_id": "V1", "file_size": 4}}}),
    );
    let answer = wait(&mock, "the answer", 1, |out| out.text.starts_with("heard:")).await;
    assert!(
        answer
            .text
            .contains("[Voice message, transcribed] turn on the lights"),
        "{answer:?}"
    );
    let mut audio = None;
    for _ in 0..250 {
        audio = mock
            .server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .find(|request| request.url.path().ends_with("/sendAudio"));
        if audio.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let body = String::from_utf8_lossy(&audio.expect("audio was sent").body).into_owned();
    assert!(
        body.contains("SPOKEN") && body.contains("reply.wav"),
        "{body}"
    );
    rig.task.abort();
}
