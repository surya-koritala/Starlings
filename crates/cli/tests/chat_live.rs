//! The chat against a live model. Ignored unless asked for, and skipped
//! without `STARLINGS_LIVE_KEY_FILE` (a file holding an Anthropic API key):
//!
//! STARLINGS_LIVE_KEY_FILE=… cargo test -p starlings-cli --test chat_live \
//!   -- --ignored --nocapture --test-threads=1
//!
//! The model is `STARLINGS_LIVE_MODEL` (default `claude-haiku-5-5`). The
//! provider's session is wrapped to record when each request reached it and
//! when its first text came back, so the client's share of the time to the
//! first token is measured on the very request the model answered.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use harness_server::{ConversationHub, HubConfig};
use kernel::connector::{
    LlmProviderAdapter, LlmRequestOptions, LlmResponse, LlmSession, ModelInfo, ProviderEventSink,
    ProviderToolDegradation, ProviderType, StandardMessage, StructuredOutput, ToolCallTier,
    ToolDefinition,
};
use kernel::conversation::TurnMode;
use kernel::{ConnectorError, ProviderId};
use starlings_cli::chat::{run, Options};
use starlings_cli::commands::Chat;
use starlings_tui::chat::crossterm::event::KeyCode;
use starlings_tui::chat::render::Screen;
use starlings_tui::chat::{keys, Input, Key, Theme};
use tokio::sync::mpsc;

#[derive(Default)]
struct Times {
    started: Mutex<Vec<Instant>>,
    first_delta: Mutex<Vec<Instant>>,
}

struct Timed {
    inner: Box<dyn LlmSession>,
    times: Arc<Times>,
}

#[async_trait]
impl LlmSession for Timed {
    async fn send(&self, messages: Vec<StandardMessage>) -> Result<LlmResponse, ConnectorError> {
        self.inner.send(messages).await
    }
    async fn send_with_tools(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.inner.send_with_tools(messages, tools).await
    }
    async fn send_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        self.inner.send_with_options(messages, tools, options).await
    }
    async fn send_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<LlmResponse, ConnectorError> {
        self.inner
            .send_controlled(messages, tools, options, cancellation)
            .await
    }
    fn enforces_max_output_tokens(&self) -> bool {
        self.inner.enforces_max_output_tokens()
    }
    fn provider_id(&self) -> &ProviderId {
        self.inner.provider_id()
    }
    fn model_id(&self) -> &str {
        self.inner.model_id()
    }
    fn estimate_prompt_tokens(&self, messages: &[StandardMessage]) -> Option<u32> {
        self.inner.estimate_prompt_tokens(messages)
    }
    fn last_attribution(&self) -> Option<(ProviderId, String)> {
        self.inner.last_attribution()
    }
    fn last_attempts(&self) -> Option<u32> {
        self.inner.last_attempts()
    }
    fn last_tool_degradation(&self) -> Option<ProviderToolDegradation> {
        self.inner.last_tool_degradation()
    }
    fn last_tool_tier(&self) -> Option<ToolCallTier> {
        self.inner.last_tool_tier()
    }
    fn model_info(&self) -> Option<ModelInfo> {
        self.inner.model_info()
    }
    async fn send_structured(
        &self,
        messages: Vec<StandardMessage>,
        output: &StructuredOutput,
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<LlmResponse, ConnectorError> {
        self.inner
            .send_structured(messages, output, options, cancellation)
            .await
    }
    fn offered_tool_definitions(&self, tools: &[ToolDefinition]) -> Option<Vec<ToolDefinition>> {
        self.inner.offered_tool_definitions(tools)
    }
    fn tool_prompt_overhead(&self, tools: &[ToolDefinition]) -> u32 {
        self.inner.tool_prompt_overhead(tools)
    }
    fn validate_tool_policy(&self, tools: &[ToolDefinition]) -> Result<(), ConnectorError> {
        self.inner.validate_tool_policy(tools)
    }
    fn handles_retries(&self) -> bool {
        self.inner.handles_retries()
    }
    fn max_provider_attempts(&self) -> u32 {
        self.inner.max_provider_attempts()
    }
    async fn send_streaming(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.inner.send_streaming(messages, tools).await
    }
    async fn send_streaming_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        self.inner
            .send_streaming_with_options(messages, tools, options)
            .await
    }
    async fn send_streaming_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<LlmResponse, ConnectorError> {
        self.inner
            .send_streaming_controlled(messages, tools, options, cancellation)
            .await
    }
    async fn send_streaming_events_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: ProviderEventSink,
    ) -> Result<LlmResponse, ConnectorError> {
        self.times.started.lock().unwrap().push(Instant::now());
        let (sender, mut receiver) = mpsc::channel(256);
        let times = Arc::clone(&self.times);
        let forward = tokio::spawn(async move {
            let mut first = true;
            while let Some(event) = receiver.recv().await {
                if std::mem::take(&mut first) {
                    times.first_delta.lock().unwrap().push(Instant::now());
                }
                events.emit(event).await;
            }
        });
        let response = self
            .inner
            .send_streaming_events_controlled(
                messages,
                tools,
                options,
                cancellation,
                ProviderEventSink::new(sender),
            )
            .await;
        let _ = forward.await;
        response
    }
}

struct TimedAdapter {
    inner: Arc<dyn LlmProviderAdapter>,
    times: Arc<Times>,
}

#[async_trait]
impl LlmProviderAdapter for TimedAdapter {
    fn id(&self) -> &ProviderId {
        self.inner.id()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn provider_type(&self) -> ProviderType {
        self.inner.provider_type()
    }
    async fn is_available(&self) -> bool {
        self.inner.is_available().await
    }
    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(Timed {
            inner: self.inner.create_session().await?,
            times: Arc::clone(&self.times),
        }))
    }
    fn max_provider_attempts(&self) -> u32 {
        self.inner.max_provider_attempts()
    }
    fn capabilities(&self) -> kernel::connector::ProviderCapabilities {
        self.inner.capabilities()
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
        self.inner.list_models().await
    }
    async fn model_info(&self, model_id: &str) -> ModelInfo {
        self.inner.model_info(model_id).await
    }
    fn translate_to_provider(&self, message: &StandardMessage) -> serde_json::Value {
        self.inner.translate_to_provider(message)
    }
    fn translate_from_provider(&self, value: &serde_json::Value) -> Option<StandardMessage> {
        self.inner.translate_from_provider(value)
    }
}

/// Bytes written, and when the output reached each length.
type Written = (Vec<u8>, Vec<(Instant, usize)>);

#[derive(Clone)]
struct Shared(Arc<Mutex<Written>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut state = self.0.lock().unwrap();
        state.0.extend_from_slice(buf);
        let length = state.0.len();
        state.1.push((Instant::now(), length));
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Live {
    rig_dir: tempfile::TempDir,
    times: Arc<Times>,
    sender: mpsc::UnboundedSender<starlings_cli::chat::TermEvent>,
    output: Shared,
    task: tokio::task::JoinHandle<std::io::Result<Chat>>,
}

const WIDTH: u16 = 110;
const HEIGHT: u16 = 45;

async fn live(profile: &str) -> Option<Live> {
    let key_file = std::env::var("STARLINGS_LIVE_KEY_FILE").ok()?;
    let key = std::fs::read_to_string(key_file).ok()?.trim().to_string();
    let model = std::env::var("STARLINGS_LIVE_MODEL").unwrap_or_else(|_| "claude-haiku-5-5".into());
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("notes.txt"), "kestrel\n").unwrap();
    std::fs::write(workspace.join("scratch.txt"), "delete me\n").unwrap();
    let mut config = kernel::config::Config {
        data_dir: dir.path().join("data"),
        llm_provider: "anthropic".into(),
        default_model: model.clone(),
        ..kernel::config::Config::default()
    };
    config.api_keys.insert("anthropic".into(), key);
    config.permission_profile = profile.into();
    // Measure the client, not the rate limiter's waits.
    config.budgets.agent_tokens_per_min = 0;
    config.budgets.tpm = 1_000_000_000;
    config.budgets.rpm = 1_000_000;
    let kernel = Arc::new(kernel::AgentKernelImpl::from_config(&config).unwrap());
    let times = Arc::new(Times::default());
    let adapter = starlings_cli::providers::provider_from_config(&config).unwrap();
    kernel
        .register_provider(Arc::new(TimedAdapter {
            inner: adapter,
            times: Arc::clone(&times),
        }))
        .unwrap();
    let hub = ConversationHub::install(&kernel, HubConfig::from_config(&config).unwrap());
    let thread = starlings_cli::commands::new_conversation(
        &kernel,
        &hub,
        &config,
        "anthropic",
        Some(workspace.clone()),
    )
    .await
    .unwrap();
    let chat = Chat {
        kernel: Arc::clone(&kernel),
        hub,
        config,
        thread,
        provider: "anthropic".into(),
        model,
        orchestrated: false,
        dry_run: false,
        workspace: Some(workspace),
        voice: Default::default(),
        session: Default::default(),
    };
    let (sender, receiver) = mpsc::unbounded_channel();
    let output = Shared(Arc::new(Mutex::new((Vec::new(), Vec::new()))));
    let mut writer = output.clone();
    let task = tokio::spawn(async move {
        let options = Options {
            version: "live",
            mode: TurnMode::Direct,
            history: None,
            continue_run: false,
            theme: Theme::PLAIN,
        };
        run(chat, options, receiver, &mut writer, (WIDTH, HEIGHT)).await
    });
    Some(Live {
        rig_dir: dir,
        times,
        sender,
        output,
        task,
    })
}

impl Live {
    fn screen(&self) -> String {
        let mut screen = Screen::new(WIDTH, HEIGHT);
        screen.feed(&self.output.0.lock().unwrap().0);
        screen.text()
    }

    fn type_text(&self, text: &str) {
        for input in keys(text) {
            self.sender.send(Ok(input)).unwrap();
        }
    }

    async fn wait(&self, done: impl Fn(&str) -> bool, what: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let screen = self.screen();
            if done(&screen) {
                return screen;
            }
            assert!(Instant::now() < deadline, "never saw {what}:\n{screen}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    async fn turns(&self, count: usize) -> String {
        self.wait(
            |screen| screen.matches("  ✻ ").count() >= count,
            "the turn end",
        )
        .await
    }

    /// When the screen first held more than `bytes` bytes of output with
    /// the agent's marker after `after`.
    fn first_text_after(&self, bytes: usize) -> Option<Instant> {
        let state = self.output.0.lock().unwrap();
        let mut previous = bytes;
        for (time, length) in &state.1 {
            if *length > previous {
                let written = String::from_utf8_lossy(&state.0[previous..*length]);
                if written.contains("● ") {
                    return Some(*time);
                }
                previous = *length;
            }
        }
        None
    }

    async fn quit(self) {
        self.type_text("/quit\n");
        let _ = tokio::time::timeout(Duration::from_secs(30), self.task).await;
        drop(self.rig_dir);
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

#[tokio::test]
#[ignore = "live model; needs STARLINGS_LIVE_KEY_FILE"]
async fn live_time_to_first_token() {
    let Some(live) = live("standard").await else {
        eprintln!("skipped: STARLINGS_LIVE_KEY_FILE is not set");
        return;
    };
    for round in 0..5 {
        let before = live.output.0.lock().unwrap().0.len();
        let enter = Instant::now();
        live.type_text(&format!(
            "Reply with the single word ok{round} and nothing else.\n"
        ));
        live.turns(round + 1).await;
        let shown = live.first_text_after(before).expect("the answer was shown");
        let started = *live.times.started.lock().unwrap().last().unwrap();
        let first = *live.times.first_delta.lock().unwrap().last().unwrap();
        println!(
            "perf: live before_request_ms={:.1} bare_ttft_ms={:.1} visible_ttft_ms={:.1} first_delta_to_screen_ms={:.3} client_overhead_ms={:.1}",
            ms(started - enter),
            ms(first - started),
            ms(shown - enter),
            ms(shown - first),
            ms((started - enter) + (shown - first))
        );
    }
    live.type_text("/cost\n");
    let screen = live
        .wait(|screen| screen.contains("  total "), "/cost")
        .await;
    let total = screen
        .lines()
        .rev()
        .find(|line| line.contains("  total "))
        .unwrap();
    println!("live: {}", total.trim());
    live.quit().await;
}

/// Tools, an approval, steering, an interrupt and the commands, end to end.
#[tokio::test]
#[ignore = "live model; needs STARLINGS_LIVE_KEY_FILE"]
async fn live_smoke_session() {
    let Some(live) = live("elevated").await else {
        eprintln!("skipped: STARLINGS_LIVE_KEY_FILE is not set");
        return;
    };
    let workspace = live.rig_dir.path().join("workspace");
    live.type_text("Use the read_file tool to read notes.txt, then tell me the word it holds.\n");
    let screen = live.turns(1).await;
    assert!(screen.contains("✓ read_file"), "{screen}");
    assert!(screen.to_lowercase().contains("kestrel"), "{screen}");

    // An approval, answered with one key.
    live.type_text("Delete the file scratch.txt with the delete_file tool.\n");
    let screen = live
        .wait(
            |screen| screen.contains("allow? y once"),
            "the approval prompt",
        )
        .await;
    assert!(screen.contains("? delete_file"), "{screen}");
    live.sender
        .send(Ok(Input::Key(Key::plain(KeyCode::Char('y')))))
        .unwrap();
    let screen = live.turns(2).await;
    assert!(screen.contains("→ approved"), "{screen}");
    assert!(!workspace.join("scratch.txt").exists());

    // A long answer, interrupted.
    live.type_text("Count slowly from 1 to 400, one number per line.\n");
    live.wait(|screen| screen.contains("\n  12"), "the count")
        .await;
    live.sender
        .send(Ok(Input::Key(Key::plain(KeyCode::Esc))))
        .unwrap();
    let screen = live.turns(3).await;
    assert!(screen.contains("✻ interrupted"), "{screen}");

    live.type_text("/retry\n");
    live.wait(
        |screen| screen.contains("Took back the last exchange"),
        "/retry",
    )
    .await;
    live.sender
        .send(Ok(Input::Key(Key::plain(KeyCode::Esc))))
        .unwrap();
    live.turns(4).await;

    for (command, expect) in [
        ("/status", "  context       "),
        ("/cost", "  total "),
        ("/compress", "compact"),
        ("/skills", "skill"),
        ("/memory", "memory"),
        ("/model", "Switch with /model"),
    ] {
        live.type_text(&format!("{command}\n"));
        let screen = live.wait(|screen| screen.contains(expect), command).await;
        let shown: Vec<&str> = screen
            .lines()
            .skip_while(|line| !line.ends_with(command))
            .take(4)
            .collect();
        println!("live: {command} → {}", shown.join(" | "));
    }
    live.type_text("/clear\n");
    live.wait(|screen| screen.contains("── new conversation"), "/clear")
        .await;
    live.type_text("/resume\n");
    live.wait(|screen| screen.contains("Resume a conversation"), "/resume")
        .await;
    live.type_text("notes");
    live.sender
        .send(Ok(Input::Key(Key::plain(KeyCode::Enter))))
        .unwrap();
    let screen = live
        .wait(
            |screen| screen.contains("Resumed "),
            "the resumed conversation",
        )
        .await;
    let status = screen.lines().last().unwrap_or_default().to_string();
    println!("live: status line → {status}");
    live.quit().await;
}

/// Replay what a terminal received (`STARLINGS_REPLAY_FILE`, for example a
/// capture of the real binary in a pseudo-terminal) and print the screen.
#[test]
#[ignore = "tool; needs STARLINGS_REPLAY_FILE"]
fn replay_terminal_capture() {
    let Ok(path) = std::env::var("STARLINGS_REPLAY_FILE") else {
        return;
    };
    let width = std::env::var("STARLINGS_REPLAY_WIDTH")
        .ok()
        .and_then(|width| width.parse().ok())
        .unwrap_or(WIDTH);
    let mut screen = Screen::new(width, HEIGHT);
    screen.feed(&std::fs::read(path).unwrap());
    println!("{}", screen.text());
}
