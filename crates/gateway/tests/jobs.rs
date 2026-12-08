//! The scheduler: a due job fires once, its answer is delivered, a restart
//! never runs a claimed occurrence again, and an agent creates a job only
//! with the owner's approval.

#[allow(dead_code)]
#[path = "../../harness/tests/suite/common.rs"]
mod common;
mod support;

use std::time::Duration;

use chrono::Utc;
use common::{Call, Reply};
use gateway::jobs::{apply, JobCommand};
use gateway::state::State;
use kernel::context::ScheduledJob;
use kernel::timers::rfc3339;
use serde_json::json;
use support::{rig, rig_in, settings, wait, Mock, TelegramMock};

fn job(
    kernel: &kernel::AgentKernelImpl,
    schedule: &str,
    deliver: Option<&str>,
    due: chrono::DateTime<Utc>,
) -> ScheduledJob {
    let mut job = kernel::timers::new_job(
        "default",
        schedule,
        "write the report",
        deliver.map(str::to_string),
        "operator",
        Utc::now(),
    )
    .unwrap();
    job.next_run_at = Some(rfc3339(due));
    kernel.context_manager.insert_scheduled_job(&job).unwrap();
    job
}

async fn finished(kernel: &kernel::AgentKernelImpl, id: &str) -> ScheduledJob {
    for _ in 0..500 {
        let job = kernel.context_manager.scheduled_job(id).unwrap().unwrap();
        if job
            .last_status
            .as_deref()
            .is_some_and(|status| status != "running")
        {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("job {id} did not finish");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_due_job_fires_once_is_delivered_and_is_not_run_again_after_a_restart() {
    let mock = TelegramMock::start().await;
    let rig = rig(mock.platform(), settings("telegram", "200"), |_: &Call| {
        Reply::Text("report ready".into())
    })
    .await;
    let now = Utc::now();
    let job = job(
        &rig.kernel,
        "every 1h",
        Some("telegram:-500"),
        now - chrono::Duration::seconds(1),
    );
    // Two scheduler passes at once (or two hosts): one run.
    let (first, second) = tokio::join!(rig.gateway.run_due(now), rig.gateway.run_due(now));
    assert_eq!(first.len() + second.len(), 1, "{first:?} {second:?}");
    let done = finished(&rig.kernel, &job.id).await;
    assert_eq!(done.last_status.as_deref(), Some("ok"));
    assert_eq!(done.last_output.as_deref(), Some("report ready"));
    assert_eq!(done.run_count, 1);
    let next = done.next_run_at.clone().unwrap();
    assert!(
        next > rfc3339(now + chrono::Duration::minutes(59)),
        "{next}"
    );
    let delivered = wait(&mock, "the delivered answer", 1, |out| {
        out.text.starts_with(&format!("Job {} (ok)", job.id))
    })
    .await;
    assert!(delivered.text.ends_with("report ready"));
    assert_eq!(rig.recorder.prompts.lock().unwrap().len(), 1);

    // Restart: a new process on the same database finds nothing due now.
    rig.task.abort();
    let support::Rig {
        dir,
        kernel,
        gateway,
        recorder,
        ..
    } = rig;
    drop((kernel, gateway, recorder));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let rig = rig_in(
        dir,
        mock.platform(),
        settings("telegram", "200"),
        |_: &Call| Reply::Text("again".into()),
    )
    .await;
    assert!(rig.gateway.run_due(Utc::now()).await.is_empty());
    let stored = rig
        .kernel
        .context_manager
        .scheduled_job(&job.id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.run_count, 1);
    assert!(rig.recorder.prompts.lock().unwrap().is_empty());
    rig.task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_was_down_catches_up_once_and_skips_a_stale_one_off_job() {
    let mock = TelegramMock::start().await;
    let rig = rig(mock.platform(), settings("telegram", "200"), |_: &Call| {
        Reply::Text("ran".into())
    })
    .await;
    let now = Utc::now();
    let hourly = job(
        &rig.kernel,
        "every 1h",
        None,
        now - chrono::Duration::hours(5),
    );
    let reminder = job(
        &rig.kernel,
        "in 1m",
        None,
        now - chrono::Duration::minutes(10),
    );
    let started = rig.gateway.run_due(now).await;
    assert_eq!(started, vec![hourly.id.clone()]);
    finished(&rig.kernel, &hourly.id).await;
    assert!(
        rig.gateway.run_due(now).await.is_empty(),
        "the missed slots run once"
    );
    let skipped = rig
        .kernel
        .context_manager
        .scheduled_job(&reminder.id)
        .unwrap()
        .unwrap();
    assert_eq!(skipped.last_status.as_deref(), Some("missed"));
    assert_eq!(skipped.run_count, 0);
    assert_eq!(skipped.next_run_at, None);
    rig.task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn job_commands_add_list_pause_resume_and_remove() {
    let mock = TelegramMock::start().await;
    let rig = rig(mock.platform(), settings("telegram", "200"), |_: &Call| {
        Reply::Text("ok".into())
    })
    .await;
    let added = apply(
        &rig.kernel,
        JobCommand::Add {
            schedule: "every monday at 9am".into(),
            prompt: "plan the week".into(),
            deliver: Some("telegram:-500".into()),
        },
        None,
    )
    .await
    .unwrap();
    let id = added
        .split_whitespace()
        .nth(2)
        .unwrap()
        .trim_end_matches(':')
        .to_string();
    let listed = apply(&rig.kernel, JobCommand::List, None).await.unwrap();
    assert!(
        listed.contains(&id)
            && listed.contains("cron 0 9 * * 1")
            && listed.contains("telegram:-500"),
        "{listed}"
    );
    apply(&rig.kernel, JobCommand::Pause { id: id.clone() }, None)
        .await
        .unwrap();
    assert!(apply(&rig.kernel, JobCommand::List, None)
        .await
        .unwrap()
        .contains("paused"));
    assert!(rig
        .gateway
        .run_due(Utc::now() + chrono::Duration::days(8))
        .await
        .is_empty());
    apply(&rig.kernel, JobCommand::Resume { id: id.clone() }, None)
        .await
        .unwrap();
    assert!(apply(
        &rig.kernel,
        JobCommand::Add {
            schedule: "whenever".into(),
            prompt: "x".into(),
            deliver: None
        },
        None
    )
    .await
    .is_err());
    assert!(apply(
        &rig.kernel,
        JobCommand::Add {
            schedule: "1h".into(),
            prompt: "x".into(),
            deliver: Some("nowhere".into())
        },
        None
    )
    .await
    .is_err());
    apply(
        &rig.kernel,
        JobCommand::RunNow { id: id.clone() },
        Some(&rig.gateway),
    )
    .await
    .unwrap();
    wait(&mock, "the run-now answer", 1, |out| {
        out.text.starts_with(&format!("Job {id} (ok)"))
    })
    .await;
    apply(&rig.kernel, JobCommand::Remove { id: id.clone() }, None)
        .await
        .unwrap();
    assert!(apply(&rig.kernel, JobCommand::Remove { id }, None)
        .await
        .is_err());
    rig.task.abort();
}

/// The model asks for a job; the owner approves in the chat; the job's
/// runs answer in that chat.
fn scheduling(call: &Call) -> Reply {
    if call.prompt.contains("summarize the news") {
        return Reply::Text("news summary".into());
    }
    match call.round() {
        0 => Reply::Tool(
            "schedule_job",
            json!({"schedule": "every day at 9am", "prompt": "summarize the news"}),
        ),
        _ => Reply::Text(format!("scheduled: {}", call.tool_results.join(" | "))),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_creates_a_job_only_with_the_owners_approval_and_it_answers_in_that_chat() {
    let mock = TelegramMock::start().await;
    let rig = rig(mock.platform(), settings("telegram", "200"), scheduling).await;
    State::update(&gateway::state::path(&rig.data), |state| {
        state.owners.insert("telegram".into(), "100".into())
    })
    .unwrap();
    let jobs = || rig.kernel.context_manager.scheduled_jobs().unwrap();

    mock.message("100", "every morning, give me the headlines")
        .await;
    let approval = wait(&mock, "the approval request", 1, |out| {
        out.text.starts_with("Approval needed")
    })
    .await;
    assert!(approval.text.contains("schedule_job"), "{approval:?}");
    assert!(jobs().is_empty(), "no job before the approval");
    let approve = approval.buttons[0].clone();
    mock.press("200", &approve).await;
    wait(&mock, "the member's refusal", 1, |out| {
        out.text.contains("Only the paired owner")
    })
    .await;
    assert!(jobs().is_empty());
    mock.press("100", &approve).await;
    wait(&mock, "the confirmation", 1, |out| {
        out.text.starts_with("scheduled:")
    })
    .await;
    let created = jobs();
    assert_eq!(created.len(), 1);
    assert!(created[0].created_by.starts_with("agent:"));
    assert_eq!(created[0].prompt, "summarize the news");

    // Make it due; its answer goes to the chat it was asked from.
    let id = created[0].id.clone();
    rig.kernel
        .context_manager
        .set_scheduled_job_paused(
            &id,
            false,
            Some(&rfc3339(Utc::now() - chrono::Duration::seconds(1))),
        )
        .unwrap();
    assert_eq!(rig.gateway.run_due(Utc::now()).await, vec![id.clone()]);
    let delivered = wait(&mock, "the job's answer", 1, |out| {
        out.text.starts_with(&format!("Job {id}"))
    })
    .await;
    assert!(delivered.text.ends_with("news summary"), "{delivered:?}");
    rig.task.abort();
}
