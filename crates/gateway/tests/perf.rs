//! What the gateway adds between a message and the first reply, with a
//! model that answers at once. Run with
//! `cargo test --release -p starlings-gateway --test perf -- --ignored --nocapture`.

#[allow(dead_code)]
#[path = "../../harness/tests/suite/common.rs"]
mod common;
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use common::{Call, Reply};
use gateway::platform::{Button, Inbound, Platform, Sent};
use gateway::state::State;
use support::{rig, settings, Mock, TelegramMock};
use tokio::sync::mpsc;

/// A platform that notes when the gateway first sends and when the final
/// text goes out.
struct Timed {
    inner: Arc<dyn Platform>,
    marks: Mutex<Vec<(Instant, String)>>,
}

#[async_trait]
impl Platform for Timed {
    fn name(&self) -> &'static str {
        self.inner.name()
    }
    fn edits(&self) -> bool {
        self.inner.edits()
    }
    fn buttons(&self) -> bool {
        self.inner.buttons()
    }
    fn max_len(&self) -> usize {
        self.inner.max_len()
    }
    async fn receive(&self, _: mpsc::Sender<Inbound>) -> Result<(), String> {
        std::future::pending().await
    }
    async fn send(&self, chat: &str, text: &str, buttons: &[Button]) -> Result<Sent, String> {
        let sent = self.inner.send(chat, text, buttons).await;
        self.marks
            .lock()
            .unwrap()
            .push((Instant::now(), text.to_string()));
        sent
    }
    async fn edit(
        &self,
        chat: &str,
        sent: &Sent,
        text: &str,
        buttons: &[Button],
    ) -> Result<(), String> {
        let edited = self.inner.edit(chat, sent, text, buttons).await;
        self.marks
            .lock()
            .unwrap()
            .push((Instant::now(), text.to_string()));
        edited
    }
}

fn percentile(values: &mut [f64], at: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * at).round() as usize]
}

#[cfg(target_os = "linux")]
fn rss_kib_and_cpu_ticks() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let rss = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|value| value.split_whitespace().next()?.parse().ok())
        .unwrap();
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .collect();
    let ticks = fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap();
    (rss, ticks)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "measurement; run explicitly"]
async fn message_to_first_reply_overhead() {
    let mock = TelegramMock::start().await;
    let timed = Arc::new(Timed {
        inner: mock.platform(),
        marks: Mutex::new(Vec::new()),
    });
    let rig = rig(
        Arc::clone(&timed) as Arc<dyn Platform>,
        settings("telegram", "200"),
        |_: &Call| Reply::Text("pong".into()),
    )
    .await;
    State::update(&gateway::state::path(&rig.data), |state| {
        state.owners.insert("telegram".into(), "100".into())
    })
    .unwrap();
    let (mut first, mut done, mut first_turn) = (Vec::new(), Vec::new(), 0.0);
    for round in 0..41 {
        timed.marks.lock().unwrap().clear();
        let started = Instant::now();
        rig.gateway
            .handle(
                "telegram",
                Inbound::Message {
                    chat: "-500".into(),
                    user: "100".into(),
                    text: format!("ping {round}"),
                    attachments: Vec::new(),
                },
            )
            .await;
        let finished = loop {
            if let Some((at, _)) = timed
                .marks
                .lock()
                .unwrap()
                .iter()
                .find(|(_, text)| text == "pong")
            {
                break *at;
            }
            tokio::time::sleep(Duration::from_micros(200)).await;
        };
        let placeholder = timed.marks.lock().unwrap()[0].0;
        let ms = |at: Instant| at.duration_since(started).as_secs_f64() * 1000.0;
        if round == 0 {
            // The first message also creates the chat's agent and thread.
            first_turn = ms(finished);
        } else {
            first.push(ms(placeholder));
            done.push(ms(finished));
        }
    }
    println!(
        "gateway overhead over {} messages (model answers at once, Telegram API on loopback):\n  first reply (placeholder sent): p50 {:.2} ms, p95 {:.2} ms\n  final answer shown: p50 {:.2} ms, p95 {:.2} ms\n  first message of a new chat (agent + thread created): {:.2} ms",
        first.len(),
        percentile(&mut first.clone(), 0.5),
        percentile(&mut first, 0.95),
        percentile(&mut done.clone(), 0.5),
        percentile(&mut done, 0.95),
        first_turn
    );
    rig.task.abort();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "measurement; run explicitly"]
async fn idle_cost_of_a_polling_gateway() {
    let (rss_before, _) = rss_kib_and_cpu_ticks();
    let mock = TelegramMock::start().await;
    let rig = rig(mock.platform(), settings("telegram", "200"), |_: &Call| {
        Reply::Text("pong".into())
    })
    .await;
    let scheduler = {
        let gateway = Arc::clone(&rig.gateway);
        tokio::spawn(async move { gateway.schedule(Duration::from_secs(1)).await })
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (rss_start, ticks_start) = rss_kib_and_cpu_ticks();
    let window = Duration::from_secs(30);
    tokio::time::sleep(window).await;
    let (rss_end, ticks_end) = rss_kib_and_cpu_ticks();
    let polls = mock.server.received_requests().await.unwrap().len();
    println!(
        "idle {}s (mock answers each poll after 20 ms, so {polls} polls; a real long poll waits 25 s): CPU {:.2}% of one core (process, includes the mock server), RSS {} KiB before the kernel, {} KiB idle, {} KiB after",
        window.as_secs(),
        (ticks_end - ticks_start) as f64 / 100.0 / window.as_secs_f64() * 100.0,
        rss_before,
        rss_start,
        rss_end
    );
    scheduler.abort();
    rig.task.abort();
}
