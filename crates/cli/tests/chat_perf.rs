//! Client overhead on the way to the first token, measured against a
//! scripted model that reports when it handed out its first delta.
//!
//! Run with `cargo test -p starlings-cli --test chat_perf -- --ignored
//! --nocapture`; each test prints one `perf:` line per measurement.

mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel::conversation::TurnMode;
use starlings_cli::session::{run_turn, Terminal};
use support::{Reply, Rig};
use tokio::sync::Notify;

fn script() -> Reply {
    let words: Vec<String> = (0..60).map(|index| format!("word{index} ")).collect();
    Reply::Stream {
        first: Duration::from_millis(300),
        chunks: words,
        gap: Duration::from_millis(10),
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// The line REPL: text appears when the turn returns.
#[tokio::test]
#[ignore = "measurement; run with --ignored --nocapture"]
async fn repl_time_to_first_visible_text() {
    let rig = Rig::new(|_| script()).await;
    let mut samples = Vec::new();
    for round in 0..5 {
        let mut out = Vec::new();
        let mut progress = Vec::new();
        let mut read_line = |_: &str| None;
        let mut terminal = Terminal {
            read_line: Some(&mut read_line),
            out: &mut out,
            progress: &mut progress,
            interrupt: Arc::new(Notify::new()),
            events: None,
            stream_text: None,
        };
        let enter = Instant::now();
        let report = run_turn(
            &rig.hub,
            rig.agent,
            &format!("say something {round}"),
            TurnMode::Direct,
            &mut terminal,
        )
        .await
        .unwrap();
        let shown = Instant::now();
        assert!(report.outcome.content.contains("word59"));
        let started = *rig.recorder.started.lock().unwrap().last().unwrap();
        let first = *rig.recorder.first_delta.lock().unwrap().last().unwrap();
        samples.push((
            ms(started - enter),
            ms(first - started),
            ms(shown - enter),
            ms(shown - first),
        ));
    }
    for (pre, bare, visible, after_first) in samples {
        println!(
            "perf: repl before_request_ms={pre:.2} bare_ttft_ms={bare:.2} visible_ttft_ms={visible:.2} after_first_delta_ms={after_first:.2}"
        );
    }
}

/// Writes that remember when each marker (`w0 `, `w1 `, …) first appeared.
#[derive(Clone)]
struct Clock(Arc<std::sync::Mutex<(Vec<Instant>, usize, u64)>>);

impl Clock {
    fn new() -> Self {
        Self(Arc::new(std::sync::Mutex::new((Vec::new(), 0, 0))))
    }

    fn seen(&self) -> Vec<Instant> {
        self.0.lock().unwrap().0.clone()
    }

    fn bytes(&self) -> u64 {
        self.0.lock().unwrap().2
    }
}

impl std::io::Write for Clock {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let now = Instant::now();
        let text = String::from_utf8_lossy(buf);
        let mut state = self.0.lock().unwrap();
        state.2 += buf.len() as u64;
        loop {
            let marker = format!("w{} ", state.1);
            if !text.contains(&marker) {
                break;
            }
            state.0.push(now);
            state.1 += 1;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn rss_kb() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .trim()
        .trim_end_matches(" kB")
        .parse()
        .ok()
}

fn chat(rig: &Rig) -> starlings_cli::commands::Chat {
    starlings_cli::commands::Chat {
        kernel: Arc::clone(&rig.kernel),
        hub: rig.hub.clone(),
        config: kernel::config::Config {
            data_dir: rig.data_dir.clone(),
            ..kernel::config::Config::default()
        },
        thread: rig.agent,
        provider: support::PROVIDER.into(),
        model: "scripted-model".into(),
        orchestrated: false,
        dry_run: false,
        workspace: None,
        voice: Default::default(),
        session: Default::default(),
    }
}

fn percentile(samples: &mut [f64], percent: usize) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[(samples.len() * percent / 100).min(samples.len() - 1)]
}

/// The full-screen chat: Enter, the turn on the hub, the frame on the
/// terminal. The markers are the model's words.
#[tokio::test]
#[ignore = "measurement; run with --ignored --nocapture"]
async fn chat_time_to_first_token() {
    let words: Vec<String> = (0..60)
        .map(|index| {
            if index % 10 == 9 {
                format!("w{index} \n")
            } else {
                format!("w{index} ")
            }
        })
        .collect();
    let rig = Rig::new(move |_| Reply::Stream {
        first: Duration::from_millis(300),
        chunks: words.clone(),
        gap: Duration::from_millis(10),
    })
    .await;
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let clock = Clock::new();
    let mut writer = clock.clone();
    let session = tokio::spawn({
        let chat = chat(&rig);
        async move {
            let options = starlings_cli::chat::Options {
                version: "perf",
                mode: TurnMode::Direct,
                history: None,
                continue_run: false,
                theme: starlings_tui::chat::Theme::default(),
            };
            starlings_cli::chat::run(chat, options, receiver, &mut writer, (120, 40)).await
        }
    });
    for round in 0..5 {
        for input in starlings_tui::chat::keys(&format!("say something {round}")) {
            sender.send(Ok(input)).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let before = clock.seen().len();
        let enter = Instant::now();
        for input in starlings_tui::chat::keys("\n") {
            sender.send(Ok(input)).unwrap();
        }
        let shown = loop {
            if let Some(shown) = clock.seen().get(before) {
                break *shown;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        };
        while clock.seen().len() < before + 60 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The next round's markers start again at w0.
        clock.0.lock().unwrap().1 = 0;
        let started = *rig.recorder.started.lock().unwrap().last().unwrap();
        let first = *rig.recorder.first_delta.lock().unwrap().last().unwrap();
        println!(
            "perf: chat before_request_ms={:.2} bare_ttft_ms={:.2} visible_ttft_ms={:.2} first_delta_to_screen_ms={:.3}",
            ms(started - enter),
            ms(first - started),
            ms(shown - enter),
            ms(shown - first)
        );
    }
    for input in starlings_tui::chat::keys("/quit\n") {
        sender.send(Ok(input)).unwrap();
    }
    session.await.unwrap().unwrap();
}

/// A long, fast stream: how late each word reaches the screen, what a frame
/// costs, and whether memory grows with the output.
#[tokio::test]
#[ignore = "measurement; run with --ignored --nocapture"]
async fn chat_long_output_latency_and_memory() {
    const WORDS: usize = 20_000;
    let words: Vec<String> = (0..WORDS)
        .map(|index| {
            if index % 12 == 11 {
                format!("w{index} \n")
            } else {
                format!("w{index} ")
            }
        })
        .collect();
    let total: usize = words.iter().map(String::len).sum();
    let rig = Rig::new(move |_| Reply::Stream {
        first: Duration::from_millis(50),
        chunks: words.clone(),
        gap: Duration::from_micros(200),
    })
    .await;
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let clock = Clock::new();
    let mut writer = clock.clone();
    let rss_before = rss_kb();
    let session = tokio::spawn({
        let chat = chat(&rig);
        async move {
            let options = starlings_cli::chat::Options {
                version: "perf",
                mode: TurnMode::Direct,
                history: None,
                continue_run: false,
                theme: starlings_tui::chat::Theme::default(),
            };
            starlings_cli::chat::run(chat, options, receiver, &mut writer, (120, 40)).await
        }
    });
    let start = Instant::now();
    for input in starlings_tui::chat::keys("write a lot\n") {
        sender.send(Ok(input)).unwrap();
    }
    while clock.seen().len() < WORDS {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "stalled at {}",
            clock.seen().len()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let seen = clock.seen();
    let emitted = rig.recorder.deltas.lock().unwrap().clone();
    let mut lag: Vec<f64> = seen
        .iter()
        .zip(&emitted)
        .map(|(shown, sent)| ms(shown.saturating_duration_since(*sent)))
        .collect();
    let stream_ms = ms(*emitted.last().unwrap() - emitted[0]);
    let screen_ms = ms(*seen.last().unwrap() - seen[0]);
    let rss_after = rss_kb();
    println!(
        "perf: chat long_output words={WORDS} bytes={total} stream_ms={stream_ms:.0} screen_ms={screen_ms:.0} lag_ms p50={:.3} p99={:.3} max={:.3} terminal_bytes={} rss_kb before={:?} after={:?}",
        percentile(&mut lag, 50),
        percentile(&mut lag, 99),
        percentile(&mut lag, 100),
        clock.bytes(),
        rss_before,
        rss_after
    );
    for input in starlings_tui::chat::keys("/quit\n") {
        sender.send(Ok(input)).unwrap();
    }
    session.await.unwrap().unwrap();
}

/// The line REPL now writes the answer as it streams.
#[tokio::test]
#[ignore = "measurement; run with --ignored --nocapture"]
async fn repl_streaming_time_to_first_visible_text() {
    let words: Vec<String> = (0..60).map(|index| format!("w{index} ")).collect();
    let rig = Rig::new(move |_| Reply::Stream {
        first: Duration::from_millis(300),
        chunks: words.clone(),
        gap: Duration::from_millis(10),
    })
    .await;
    for round in 0..5 {
        let clock = Clock::new();
        let mut text = clock.clone();
        let mut out = Vec::new();
        let mut progress = Vec::new();
        let mut read_line = |_: &str| None;
        let mut terminal = Terminal {
            read_line: Some(&mut read_line),
            out: &mut out,
            progress: &mut progress,
            interrupt: Arc::new(Notify::new()),
            events: None,
            stream_text: Some(&mut text),
        };
        let enter = Instant::now();
        run_turn(
            &rig.hub,
            rig.agent,
            &format!("say something {round}"),
            TurnMode::Direct,
            &mut terminal,
        )
        .await
        .unwrap();
        let shown = clock.seen()[0];
        let started = *rig.recorder.started.lock().unwrap().last().unwrap();
        let first = *rig.recorder.first_delta.lock().unwrap().last().unwrap();
        println!(
            "perf: repl_streaming before_request_ms={:.2} bare_ttft_ms={:.2} visible_ttft_ms={:.2} first_delta_to_screen_ms={:.3}",
            ms(started - enter),
            ms(first - started),
            ms(shown - enter),
            ms(shown - first)
        );
    }
}
