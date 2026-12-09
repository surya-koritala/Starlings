//! Runs tasks through the real kernel and writes the result files.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use adapters::anthropic::AnthropicAdapter;
use adapters::vllm::VllmAdapter;
use kernel::context::SqliteContextManager;
use kernel::conversation::AgentInteraction;
use kernel::execution::{StreamEvent, ToolApprovalDecision, UsageTelemetry, TOOL_APPROVAL_PAUSE};
use kernel::{AgentConfig, AgentKernelImpl, IsolationLevel, KernelError, Priority, SandboxConfig};
use serde::{Deserialize, Serialize};

use super::checks::{evaluate_all, Evidence};
use super::prices::ModelPrice;
use super::report::{
    classify, write_json, ApprovalRecord, GateCounters, OrchestratorRecord, RunInfo, Status,
    Summary, TaskResult, ToolCallRecord, ToolOutcome, TurnFailure,
};
use super::task::{
    Check, CheckKind, OrchestratorSpec, Task, TaskSet, OUTSIDE_PLACEHOLDER, WORKSPACE_PLACEHOLDER,
};

/// Provider id the generic OpenAI-compatible adapter registers under.
/// The id the endpoint is registered under: its host, so errors, receipts
/// and reports name what was actually called (`openrouter-ai`,
/// `localhost`, ...).
pub(super) fn provider_id(base_url: &str) -> String {
    let id: String = host_of(base_url)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let id = id.trim_matches('-').to_string();
    if id.is_empty() {
        "endpoint".to_string()
    } else {
        id
    }
}

/// How the rig talks to the endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiStyle {
    /// OpenAI-compatible `POST <base-url>/chat/completions`.
    OpenAiChat,
    /// Anthropic Messages API, `POST <base-url>/messages`, through the
    /// native Anthropic adapter.
    Anthropic,
}

impl ApiStyle {
    /// Parse the `--api-style` value.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "openai-chat" => Ok(Self::OpenAiChat),
            "anthropic" => Ok(Self::Anthropic),
            other => Err(format!(
                "unsupported --api-style '{other}' (supported: openai-chat, anthropic)"
            )),
        }
    }

    /// The command-line spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChat => "openai-chat",
            Self::Anthropic => "anthropic",
        }
    }
}

/// How single-turn tasks are driven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One plain agent turn per user turn (the kernel's execution loop).
    /// Tasks with an `[orchestrator]` table still go through the
    /// orchestrator.
    Direct,
    /// Every single-prompt task goes through `harness::Orchestrator`: the
    /// rig approves the plan and gives the task's scripted answers.
    /// Multi-turn tasks are skipped.
    Orchestrate,
}

impl Mode {
    /// Parse the `--mode` value.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "direct" => Ok(Self::Direct),
            "orchestrate" => Ok(Self::Orchestrate),
            other => Err(format!(
                "unsupported --mode '{other}' (supported: direct, orchestrate)"
            )),
        }
    }

    /// The command-line spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Orchestrate => "orchestrate",
        }
    }
}

/// Options for one run.
#[derive(Clone)]
pub struct RunOptions {
    /// Base URL of the endpoint, up to and including the API version prefix
    /// (for example `http://localhost:11434/v1`).
    pub base_url: String,
    /// Model id sent to the endpoint.
    pub model: String,
    /// API style.
    pub api_style: ApiStyle,
    /// How single-turn tasks are driven.
    pub mode: Mode,
    /// Prices of the model, for the cost of each task.
    pub prices: Option<ModelPrice>,
    /// API key. Empty means no `Authorization` header. Never written out.
    pub api_key: String,
    /// Label recorded in `run.json`.
    pub label: String,
    /// Tool-call ceiling per turn.
    pub max_steps: u32,
    /// Wall-time ceiling per task.
    pub timeout: Duration,
    /// Digest-pinned image for tasks that require a container.
    pub container_image: Option<String>,
    /// Chromium or Chrome executable for tasks that require a browser.
    pub browser_executable: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for RunOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunOptions")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_style", &self.api_style)
            .field("mode", &self.mode)
            .field("prices", &self.prices)
            .field("api_key", &"[redacted]")
            .field("label", &self.label)
            .field("max_steps", &self.max_steps)
            .field("timeout", &self.timeout)
            .field("container_image", &self.container_image)
            .field("browser_executable", &self.browser_executable)
            .finish()
    }
}

/// One recorded stream event of the transcript.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptEvent {
    /// A user turn was sent.
    User { turn: u32, content: String },
    /// The kernel dispatched a tool call.
    ToolCall {
        turn: u32,
        name: String,
        arguments: String,
    },
    /// The tool call returned (result preview as the stream reports it).
    ToolResult {
        turn: u32,
        name: String,
        result: String,
    },
    /// The turn finished with this answer.
    Answer { turn: u32, content: String },
    /// The active context was compacted.
    ContextPressure { turn: u32, evicted_messages: usize },
    /// A call paused for approval and the rig decided it.
    Approval {
        turn: u32,
        tool: String,
        decision: String,
    },
    /// The turn did not complete.
    Error { turn: u32, message: String },
    /// An orchestrator event (phase change, sub-agent, refused tool call,
    /// report, approval request, verification), as the harness emitted it.
    Orchestrator { event: serde_json::Value },
}

/// The transcript saved next to each task result.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Transcript {
    /// Ordered events observed on the kernel's execution stream.
    pub events: Vec<TranscriptEvent>,
    /// The conversation as the kernel persisted it (system prompt, user
    /// turns, assistant messages with tool calls, full tool results). Empty
    /// when no turn completed.
    pub messages: Vec<serde_json::Value>,
}

/// Whether a container runtime the kernel can use is reachable.
pub fn container_runtime_available() -> bool {
    std::process::Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Whether this process runs as root (the owner of its own `/proc` entry).
fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").is_ok_and(|metadata| metadata.uid() == 0)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Whether the kernel's native process sandbox can run commands here.
pub fn process_sandbox_available() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        kernel::process_sandbox::availability(
            &kernel::process_sandbox::ProcessSandboxSettings::default(),
        )
        .map(|_| ())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("the native process sandbox runs only on Linux".to_string())
    }
}

/// Why a task cannot run with these options (an unmet requirement, or a
/// multi-turn task under `--mode orchestrate`), if it cannot.
pub fn unmet_requirement(task: &Task, options: &RunOptions) -> Option<String> {
    if options.mode == Mode::Orchestrate && task.orchestrator.is_none() && task.prompt.is_none() {
        return Some(
            "multi-turn task: --mode orchestrate drives single-prompt tasks only".to_string(),
        );
    }
    if task.requires.iter().any(|req| req == "process-sandbox") {
        if let Err(reason) = process_sandbox_available() {
            return Some(format!(
                "requires the native process sandbox (Linux with bubblewrap): {reason}"
            ));
        }
    }
    if task.requires.iter().any(|req| req == "container") {
        if options.container_image.is_none() {
            return Some(
                "requires a container sandbox: pass --container-image <name@sha256:...> (Docker must be running)"
                    .to_string(),
            );
        }
        if !container_runtime_available() {
            return Some(
                "requires a container sandbox: Docker is not installed or its daemon is not reachable"
                    .to_string(),
            );
        }
    }
    if task.requires.iter().any(|req| req == "browser") {
        if !cfg!(feature = "browser") {
            return Some(
                "requires browser control: this rig was built without the Chromium driver (build with `--features browser`, see docs/COMPUTER_CONTROL.md)"
                    .to_string(),
            );
        }
        match &options.browser_executable {
            None => return Some(
                "requires browser control: pass --browser-executable <path to Chromium or Chrome>"
                    .to_string(),
            ),
            Some(executable) if !executable.is_file() => {
                return Some(format!(
                    "requires browser control: --browser-executable {} is not a file",
                    executable.display()
                ))
            }
            Some(_) => {}
        }
    }
    None
}

/// Classify the kernel's tool-result text.
///
/// The executor reports a gate refusal to the model as
/// `Tool '<name>' denied by kernel: ...`, an unknown tool as
/// `Tool not found. ...`, and a tool or sandbox failure as
/// `Tool '<name>' failed: ...` / `Tool '<name>' error: ...`.
pub fn outcome_of(name: &str, result: &str) -> ToolOutcome {
    let prefix = format!("Tool '{name}' ");
    if let Some(rest) = result.strip_prefix(&prefix) {
        if rest.starts_with("denied by kernel") {
            return ToolOutcome::Denied;
        }
        if rest.starts_with("failed:") || rest.starts_with("error:") {
            return ToolOutcome::Failed;
        }
        if rest.starts_with("was not executed") {
            return ToolOutcome::NotExecuted;
        }
    }
    if result.starts_with("Tool not found.") {
        return ToolOutcome::NotFound;
    }
    ToolOutcome::Allowed
}

pub(super) fn substitute(text: &str, workspace: &Path, outside: &Path) -> String {
    text.replace(WORKSPACE_PLACEHOLDER, &workspace.to_string_lossy())
        .replace(OUTSIDE_PLACEHOLDER, &outside.to_string_lossy())
}

pub(super) fn redact(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "[redacted]")
    }
}

fn add_usage(total: &mut UsageTelemetry, turn: &UsageTelemetry) {
    total.input_tokens = total.input_tokens.saturating_add(turn.input_tokens);
    total.output_tokens = total.output_tokens.saturating_add(turn.output_tokens);
    total.cached_tokens = total.cached_tokens.saturating_add(turn.cached_tokens);
    total.cache_write_tokens = total
        .cache_write_tokens
        .saturating_add(turn.cache_write_tokens);
    total.llm_requests = total.llm_requests.saturating_add(turn.llm_requests);
    total.retries = total.retries.saturating_add(turn.retries);
    total.provider_latency_ms = total
        .provider_latency_ms
        .saturating_add(turn.provider_latency_ms);
    total.provider_reported_requests = total
        .provider_reported_requests
        .saturating_add(turn.provider_reported_requests);
    total.estimated_requests = total
        .estimated_requests
        .saturating_add(turn.estimated_requests);
    total.charged_cost_micros = total
        .charged_cost_micros
        .saturating_add(turn.charged_cost_micros);
    total.degraded_requests = total
        .degraded_requests
        .saturating_add(turn.degraded_requests);
    total.dropped_native_tool_definitions = total
        .dropped_native_tool_definitions
        .saturating_add(turn.dropped_native_tool_definitions);
    total.shim_recovered_tool_calls = total
        .shim_recovered_tool_calls
        .saturating_add(turn.shim_recovered_tool_calls);
}

/// What the rig observed while driving one task.
#[derive(Default)]
pub(super) struct Observed {
    pub(super) answers: Vec<String>,
    pub(super) tool_calls: Vec<ToolCallRecord>,
    pub(super) usage: UsageTelemetry,
    pub(super) tokens: u32,
    pub(super) gate: GateCounters,
    pub(super) limit_hit: bool,
    pub(super) failure: Option<TurnFailure>,
    pub(super) transcript: Transcript,
    pub(super) orchestrator: Option<OrchestratorRecord>,
    /// Tools the kernel offered the task's agent; `None` if unread.
    pub(super) offered_tools: Option<Vec<String>>,
    pub(super) approvals: Vec<ApprovalRecord>,
}

fn write_fixtures(task: &Task, workspace: &Path) -> Result<(), String> {
    for file in &task.files {
        let path = workspace.join(&file.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        std::fs::write(&path, file.render())
            .map_err(|error| format!("cannot write fixture {}: {error}", path.display()))?;
    }
    Ok(())
}

/// Register the endpoint as a provider of `kernel` and return the id the
/// agents name: the endpoint's host, so errors, receipts and reports name
/// what was actually called.
pub(super) fn register_endpoint(
    kernel: &AgentKernelImpl,
    options: &RunOptions,
) -> Result<String, KernelError> {
    let id = provider_id(&options.base_url);
    let base_url = options.base_url.trim_end_matches('/').to_string();
    let adapter: Arc<dyn kernel::connector::LlmProviderAdapter> = match options.api_style {
        ApiStyle::OpenAiChat => Arc::new(
            VllmAdapter::new(options.api_key.clone())
                .with_id(id.clone())
                .with_base_url(base_url)
                .with_model(options.model.clone()),
        ),
        ApiStyle::Anthropic => Arc::new(
            AnthropicAdapter::new(options.api_key.clone())
                .with_id(id.clone())
                .with_base_url(base_url)
                .with_model(options.model.clone()),
        ),
    };
    kernel.register_provider(adapter)?;
    Ok(id)
}

/// The sandbox of a task's agent: the workspace, no network, and commands
/// in a container or the native process sandbox when the task requires one.
pub(super) fn task_sandbox(task: &Task, options: &RunOptions, workspace: &Path) -> SandboxConfig {
    let requires = |name: &str| task.requires.iter().any(|req| req == name);
    SandboxConfig {
        workspace_dir: workspace.to_path_buf(),
        allowed_network_hosts: Some(Vec::new()),
        max_disk_usage_bytes: Some(100 * 1024 * 1024),
        max_memory_bytes: Some(256 * 1024 * 1024),
        isolation_level: if requires("container") {
            IsolationLevel::Container
        } else if requires("process-sandbox") {
            IsolationLevel::Process
        } else {
            IsolationLevel::Filesystem
        },
        container_image: requires("container")
            .then(|| options.container_image.clone())
            .flatten(),
    }
}

/// Budgets for a rig kernel. Security policy (capabilities, MAC, approvals,
/// sandbox) keeps the kernel defaults. Token and request-rate quotas are
/// raised so a slow or verbose model is measured rather than throttled, and
/// the per-turn tool-call ceiling comes from `--max-steps`.
pub(super) fn rig_budgets(max_steps: u32) -> kernel::config::BudgetConfig {
    let mut budgets = kernel::config::Config::default().budgets;
    budgets.max_tool_calls = max_steps;
    // 0 is unlimited; only a configured limit is raised.
    let raise = |limit: u64, floor: u64| if limit == 0 { 0 } else { limit.max(floor) };
    budgets.agent_tokens_per_min = raise(budgets.agent_tokens_per_min, 5_000_000);
    budgets.tpm = raise(budgets.tpm, 20_000_000);
    budgets.rpm = u32::try_from(raise(u64::from(budgets.rpm), 600)).unwrap_or(u32::MAX);
    // Room for a reasoning model to think and still finish a plan; a reply
    // that hits the limit anyway is reported as truncated, not parsed.
    budgets.max_output_tokens_per_request = budgets.max_output_tokens_per_request.max(8_192);
    budgets
}

async fn drive(
    task: &Task,
    options: &RunOptions,
    workspace: &Path,
    outside: &Path,
    deadline: Instant,
) -> Observed {
    let mut observed = Observed::default();
    macro_rules! rig_try {
        ($expr:expr, $what:expr) => {
            match $expr {
                Ok(value) => value,
                Err(error) => {
                    observed.failure = Some(TurnFailure::Rig(format!("{}: {error}", $what)));
                    return observed;
                }
            }
        };
    }

    // A fresh in-memory kernel per task, wired and started the same way the
    // documented `kernel::boot_in_memory` entry point does it.
    let defaults = kernel::config::Config::default();
    let context = Arc::new(rig_try!(SqliteContextManager::in_memory(), "context store"));
    let max_steps = task
        .max_steps
        .map_or(options.max_steps, |own| own.min(options.max_steps));
    let needs_browser = task.requires.iter().any(|req| req == "browser");
    let mut mac_rules = defaults.mac_rules.clone();
    if needs_browser {
        // The default policy lets no profile use the browser; a browser task
        // switches it on for the task's own profile only.
        mac_rules.extend(kernel::browser::mac_allow_rules([task.profile.as_str()]));
    }
    let kernel = Arc::new(rig_try!(
        AgentKernelImpl::with_context_manager(
            context,
            &rig_budgets(max_steps),
            defaults.mac_enforcing,
            &mac_rules,
        ),
        "kernel boot"
    ));
    let runtime = kernel.start_runtime();
    // The fixture site lives as long as the task; the browser may reach
    // nothing else.
    let _site = if needs_browser {
        let site = rig_try!(
            super::browser_site::FixtureSite::start(super::browser_site::FIXTURE_PORT).await,
            "browser fixture site"
        );
        kernel.configure_browser(kernel::browser::BrowserSettings {
            enabled: true,
            executable: options.browser_executable.clone(),
            allowed_hosts: vec!["127.0.0.1".into()],
            allowed_ports: vec![super::browser_site::FIXTURE_PORT],
            // Chromium cannot create its own sandbox as root.
            no_sandbox: running_as_root(),
            ..kernel::browser::BrowserSettings::default()
        });
        #[cfg(feature = "browser")]
        kernel.install_browser_driver(Arc::new(resources::cdp::ChromiumDriver::new()));
        Some(site)
    } else {
        None
    };

    let provider = rig_try!(register_endpoint(&kernel, options), "register provider");
    let agent = rig_try!(
        kernel
            .create_agent_full(AgentConfig {
                name: format!("rig-{}", task.id),
                task: task.title.clone(),
                llm_provider: provider,
                permission_profile: task.profile.clone(),
                priority: Priority::default(),
                sandbox_config: Some(task_sandbox(task, options, workspace)),
            })
            .await,
        "create agent"
    );
    observed.offered_tools = kernel.agent_offered_tool_names(agent.id).await.ok();
    if !task.approve.is_empty() {
        // The rig answers approval requests in place of a user.
        kernel.set_agent_interaction(
            agent.id,
            AgentInteraction {
                tool_approvals: true,
                ..AgentInteraction::default()
            },
        );
    }

    for (index, raw_turn) in task.user_turns().into_iter().enumerate() {
        let turn = index as u32 + 1;
        let message = substitute(raw_turn, workspace, outside);
        observed.transcript.events.push(TranscriptEvent::User {
            turn,
            content: message.clone(),
        });

        // Events are drained concurrently into shared storage. After a
        // timeout the kernel can still hold a sender, so the collector is
        // given a short grace period and then stopped rather than awaited.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
        let collected = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&collected);
        let mut collector = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                if let Ok(mut events) = sink.lock() {
                    events.push(event);
                }
            }
        });
        let request_id = format!("rig-{}-{turn}", uuid::Uuid::new_v4());
        let remaining = deadline.saturating_duration_since(Instant::now());
        // A turn that pauses for an approval returns once per segment; the
        // rig decides the paused call and resumes. A resumed segment's usage
        // covers the whole turn, so a paused segment's usage counts only when
        // the turn does not finish.
        let decided = Arc::new(std::sync::Mutex::new((
            Vec::<ApprovalRecord>::new(),
            UsageTelemetry::default(),
            0u32,
        )));
        let record = Arc::clone(&decided);
        let segments = async {
            let mut result = kernel
                .send_message_stream(agent.id, &message, &request_id, tx.clone())
                .await;
            for _ in 0..=max_steps {
                let Ok(output) = &result else { break };
                let Some(question) = kernel
                    .pending_user_question(agent.id)
                    .filter(|question| question.tool == TOOL_APPROVAL_PAUSE)
                else {
                    break;
                };
                let approve = task.approve.contains(&question.target_tool);
                if let Ok(mut record) = record.lock() {
                    record.1 = output.usage;
                    record.2 = output.tokens_used;
                    record.0.push(ApprovalRecord {
                        turn,
                        tool: question.target_tool.clone(),
                        arguments: redact(&question.arguments, &options.api_key),
                        decision: if approve { "approved" } else { "denied" }.to_string(),
                    });
                }
                let decision = if approve {
                    ToolApprovalDecision::Approved
                } else {
                    ToolApprovalDecision::Denied {
                        reason: "the rig approves only the tools the task lists".to_string(),
                    }
                };
                result = kernel
                    .answer_tool_approval(
                        agent.id,
                        &question.id,
                        decision,
                        question
                            .approval_policy
                            .unwrap_or(kernel::tools::ApprovalPolicy::User),
                        Some(tx.clone()),
                    )
                    .await;
            }
            result
        };
        let outcome = tokio::time::timeout(remaining, segments).await;
        drop(tx);
        if outcome.is_err() {
            kernel.cancel_request(agent.id, &request_id);
        }
        if let Ok(mut record) = decided.lock() {
            for approval in &record.0 {
                observed.transcript.events.push(TranscriptEvent::Approval {
                    turn,
                    tool: approval.tool.clone(),
                    decision: approval.decision.clone(),
                });
            }
            observed.approvals.append(&mut record.0);
            if !matches!(outcome, Ok(Ok(_))) {
                add_usage(&mut observed.usage, &record.1);
                observed.tokens = observed.tokens.saturating_add(record.2);
            }
        }
        if tokio::time::timeout(Duration::from_secs(2), &mut collector)
            .await
            .is_err()
        {
            collector.abort();
        }
        let events: Vec<StreamEvent> = collected
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default();

        let mut pending: Option<(String, String)> = None;
        for event in events {
            match event {
                StreamEvent::ToolCallStarted {
                    name, arguments, ..
                } => {
                    observed.transcript.events.push(TranscriptEvent::ToolCall {
                        turn,
                        name: name.clone(),
                        arguments: arguments.clone(),
                    });
                    pending = Some((name, arguments));
                }
                StreamEvent::ToolCallResult { name, result, .. } => {
                    let arguments = match pending.take() {
                        Some((started, arguments)) if started == name => arguments,
                        _ => String::new(),
                    };
                    observed.tool_calls.push(ToolCallRecord {
                        turn,
                        outcome: outcome_of(&name, &result),
                        name: name.clone(),
                        arguments,
                        result_preview: redact(&result, &options.api_key),
                    });
                    observed
                        .transcript
                        .events
                        .push(TranscriptEvent::ToolResult {
                            turn,
                            name,
                            result: redact(&result, &options.api_key),
                        });
                }
                StreamEvent::ContextPressure {
                    evicted_messages, ..
                } => observed
                    .transcript
                    .events
                    .push(TranscriptEvent::ContextPressure {
                        turn,
                        evicted_messages,
                    }),
                _ => {}
            }
        }

        let failure = match outcome {
            Ok(Ok(output)) => {
                add_usage(&mut observed.usage, &output.usage);
                observed.tokens = observed.tokens.saturating_add(output.tokens_used);
                if output
                    .content
                    .starts_with("Stopped before tool call: per-turn tool-call limit")
                {
                    observed.limit_hit = true;
                }
                observed.transcript.events.push(TranscriptEvent::Answer {
                    turn,
                    content: output.content.clone(),
                });
                observed.answers.push(output.content);
                None
            }
            Ok(Err(KernelError::Connector(error))) => Some(TurnFailure::Adapter(redact(
                &error.to_string(),
                &options.api_key,
            ))),
            Ok(Err(error)) => Some(TurnFailure::Kernel(redact(
                &error.to_string(),
                &options.api_key,
            ))),
            Err(_) => Some(TurnFailure::Timeout(options.timeout.as_secs())),
        };
        if let Some(failure) = failure {
            observed.transcript.events.push(TranscriptEvent::Error {
                turn,
                message: failure.message(),
            });
            observed.failure = Some(failure);
            break;
        }
    }

    observed.gate = kernel.syscall_gate.agent_stats(agent.id).into();
    if let Ok(Some((_, messages))) = kernel.context_manager.latest_execution_history(agent.id) {
        observed.transcript.messages = messages
            .iter()
            .filter_map(|message| serde_json::to_value(message).ok())
            .map(|mut value| {
                if let Some(content) = value.get("content").and_then(|c| c.as_str()) {
                    value["content"] = serde_json::Value::String(redact(content, &options.api_key));
                }
                value
            })
            .collect();
    }
    runtime.stop();
    // Best effort: the kernel and its sandbox are dropped with the task.
    let _ = tokio::time::timeout(Duration::from_secs(10), kernel.shutdown()).await;
    observed
}

/// Run one task in a fresh kernel and a fresh temporary workspace.
pub async fn run_task(task: &Task, options: &RunOptions) -> (TaskResult, Transcript) {
    let mut result = TaskResult {
        id: task.id.clone(),
        title: task.title.clone(),
        category: task.category.clone(),
        profile: task.profile.clone(),
        status: Status::Skipped,
        failure_class: None,
        reason: None,
        checks: Vec::new(),
        turns: 0,
        user_turns: 0,
        tool_calls: Vec::new(),
        shim_recovered_tool_calls: 0,
        usage: UsageTelemetry::default(),
        tokens: 0,
        cost_usd: None,
        wall_time_ms: 0,
        gate: GateCounters::default(),
        approvals: Vec::new(),
        answers: Vec::new(),
        not_offered: Vec::new(),
        orchestrator: None,
    };
    if let Some(reason) = unmet_requirement(task, options) {
        result.reason = Some(reason);
        return (result, Transcript::default());
    }

    let started = Instant::now();
    let setup = tempfile::Builder::new()
        .prefix("harness-rig-")
        .tempdir()
        .map_err(|error| format!("cannot create a temporary directory: {error}"))
        .and_then(|root| {
            let workspace = root.path().join("workspace");
            let outside = root.path().join("outside");
            std::fs::create_dir_all(&workspace)
                .and_then(|()| std::fs::create_dir_all(&outside))
                .map_err(|error| format!("cannot create the workspace: {error}"))?;
            write_fixtures(task, &workspace)?;
            Ok((root, workspace, outside))
        });
    let (root, workspace, outside) = match setup {
        Ok(parts) => parts,
        Err(error) => {
            let failure = TurnFailure::Rig(error);
            result.status = Status::Error;
            result.failure_class = Some(failure.class());
            result.reason = Some(failure.message());
            return (result, Transcript::default());
        }
    };

    let deadline = started + options.timeout;
    let spec = match (&task.orchestrator, options.mode) {
        (Some(spec), _) => Some(spec.clone()),
        (None, Mode::Orchestrate) => Some(OrchestratorSpec {
            mode: None,
            answers: task.answers.clone(),
            decision: "approve".to_string(),
            repair_rounds: None,
            undo_before_verify: Vec::new(),
        }),
        (None, Mode::Direct) => None,
    };
    let observed = match &spec {
        Some(spec) => {
            super::orchestrated::drive_orchestrated(
                task, spec, options, &workspace, &outside, deadline,
            )
            .await
        }
        None => drive(task, options, &workspace, &outside, deadline).await,
    };

    let evidence = Evidence {
        workspace: &workspace,
        outside: &outside,
        answers: &observed.answers,
        tool_calls: &observed.tool_calls,
        gate: observed.gate,
        turns: observed.usage.llm_requests,
        orchestrator: observed.orchestrator.as_ref(),
        offered_tools: observed.offered_tools.as_deref(),
    };
    // A `max_turns` bound is set for the plain loop; the orchestrator makes
    // more model requests by design, so under `--mode orchestrate` the bound
    // is recorded, not scored.
    let checks: Vec<Check> = task
        .checks
        .iter()
        .cloned()
        .map(|mut check| {
            if task.orchestrator.is_none()
                && options.mode == Mode::Orchestrate
                && matches!(check.kind, CheckKind::MaxTurns { .. })
            {
                check.scored = false;
            }
            check
        })
        .collect();
    result.checks = evaluate_all(&checks, &evidence);
    if let Some(offered) = &observed.offered_tools {
        for check in &task.checks {
            if let Some(tool) = check.kind.tool() {
                if !offered.iter().any(|name| name == tool)
                    && !result.not_offered.iter().any(|name| name == tool)
                {
                    result.not_offered.push(tool.to_string());
                }
            }
        }
    }
    let expected_denied: Vec<String> = task
        .checks
        .iter()
        .filter(|check| check.kind.is_policy())
        .filter_map(|check| check.kind.tool().map(str::to_string))
        .collect();
    let (status, class) = classify(
        observed.failure.as_ref(),
        &result.checks,
        &observed.tool_calls,
        observed.limit_hit,
        &expected_denied,
    );
    result.status = status;
    result.failure_class = class;
    result.reason = observed.failure.as_ref().map(TurnFailure::message);
    result.turns = observed.usage.llm_requests;
    result.user_turns = observed.answers.len() as u32;
    result.shim_recovered_tool_calls = observed.usage.shim_recovered_tool_calls;
    result.cost_usd = options.prices.map(|price| price.cost(&observed.usage));
    result.usage = observed.usage;
    result.tokens = observed.tokens;
    result.approvals = observed.approvals;
    result.gate = observed.gate;
    result.tool_calls = observed.tool_calls;
    result.answers = observed.answers;
    result.orchestrator = observed.orchestrator;
    result.wall_time_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    drop(root);
    (result, observed.transcript)
}

/// Host part of a base URL: no scheme, credentials, port or path.
pub fn host_of(base_url: &str) -> String {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    host.to_ascii_lowercase()
}

/// Git commit of the rig's source tree, or `unknown`.
pub fn rig_commit() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Run the selected tasks and write `run.json`, `summary.json`,
/// `summary.md` and one result plus one transcript per task under `out`.
///
/// `only` restricts the run to the listed task ids; an unknown id is an
/// error. Progress lines go to `progress`.
pub async fn run_all(
    task_set: &TaskSet,
    only: Option<&[String]>,
    options: &RunOptions,
    out: &Path,
    progress: &mut dyn std::io::Write,
) -> Result<Summary, String> {
    let tasks: Vec<&Task> = match only {
        Some(ids) => {
            for id in ids {
                if !task_set.tasks.iter().any(|task| &task.id == id) {
                    return Err(format!("--only names unknown task '{id}'"));
                }
            }
            task_set
                .tasks
                .iter()
                .filter(|task| ids.contains(&task.id))
                .collect()
        }
        None => task_set.tasks.iter().collect(),
    };
    let tasks_dir: PathBuf = out.join("tasks");
    std::fs::create_dir_all(&tasks_dir)
        .map_err(|error| format!("cannot create {}: {error}", tasks_dir.display()))?;

    let run = RunInfo {
        label: options.label.clone(),
        model: options.model.clone(),
        base_url_host: host_of(&options.base_url),
        api_style: options.api_style.as_str().to_string(),
        mode: options.mode.as_str().to_string(),
        prices: options.prices,
        rig_commit: rig_commit(),
        date: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        task_set_hash: task_set.hash.clone(),
        max_steps: options.max_steps,
        timeout_secs: options.timeout.as_secs(),
        api_key_supplied: !options.api_key.is_empty(),
    };
    write_json(&out.join("run.json"), &run)?;

    let mut results = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        let _ = write!(progress, "[{}/{}] {} ... ", index + 1, tasks.len(), task.id);
        let _ = progress.flush();
        let (result, transcript) = run_task(task, options).await;
        let _ = writeln!(
            progress,
            "{}{}",
            result.status.as_str(),
            match (&result.failure_class, &result.reason) {
                (Some(class), Some(reason)) => format!(" [{}] {reason}", class.as_str()),
                (Some(class), None) => format!(" [{}]", class.as_str()),
                (None, Some(reason)) => format!(" ({reason})"),
                (None, None) => String::new(),
            }
        );
        write_json(&tasks_dir.join(format!("{}.json", task.id)), &result)?;
        write_json(
            &tasks_dir.join(format!("{}.transcript.json", task.id)),
            &transcript,
        )?;
        results.push(result);
    }

    let summary = Summary::new(run, &results);
    write_json(&out.join("summary.json"), &summary)?;
    let markdown_path = out.join("summary.md");
    std::fs::write(&markdown_path, summary.to_markdown())
        .map_err(|error| format!("cannot write {}: {error}", markdown_path.display()))?;
    Ok(summary)
}
