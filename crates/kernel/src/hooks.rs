//! Operator hooks on the tool-call path and around it.
//!
//! Linux analogue: Linux Security Module (LSM) hooks and audit hooks in the
//! syscall path, with the decision made in user space the way a `seccomp`
//! user-notification supervisor makes it. A hook is an operator-configured
//! program (or an HTTP address) that is run at a fixed point: see
//! [`HookEvent`] for every event and `docs/HOOKS.md` for the fields each
//! carries. What a reply can do depends on the event ([`HookPower`]):
//!
//! | Power | Events | What the reply can do |
//! |---|---|---|
//! | gate | `pre_tool_use` | deny the call with a reason, or raise no objection; any failure denies |
//! | decide | `user_prompt_submit`, `pre_gateway_dispatch` | refuse, or add a bounded marked note; a failure is ignored unless the hook is `fail_closed` |
//! | note | `post_tool_use` | add a bounded note to the result, marked as hook output |
//! | observe | every other event | nothing |
//!
//! A hook can only take away. "allow" means "no objection": the gate still
//! runs every stage of its decision function afterwards, approval included,
//! so no hook reply can approve a call, skip a stage, or widen a capability.
//!
//! Hooks run inside the native process sandbox (bubblewrap + seccomp, the
//! same launcher `run_command` uses) with the agent's workspace bound
//! read-only and no network. The event arrives as one JSON object on
//! standard input; the reply is one JSON object on standard output. A
//! `pre_tool_use` hook that times out, exits non-zero, cannot be started,
//! or replies with anything but `{"decision":"allow"}` or
//! `{"decision":"deny","reason":"..."}` denies the call (fail closed). Any
//! other hook's failure is ignored for the turn and recorded. Every run is
//! written to the audit log and listed in the run receipt.
//!
//! Workspace hooks (`.starlings/hooks.toml` in the agent's workspace) are
//! repository content, which is untrusted, so they are read only when the
//! operator sets `allow_workspace_hooks = true`. They cannot ask for extra
//! read-only host paths.

use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::AgentId;

/// Default time a hook may run, in milliseconds.
pub const DEFAULT_HOOK_TIMEOUT_MS: u64 = 5_000;
/// Longest `timeout_ms` a hook may ask for: the sandbox's own wall clock.
pub const MAX_HOOK_TIMEOUT_MS: u64 = 30_000;
/// Cap on each of a hook's standard output and error streams.
pub const HOOK_MAX_OUTPUT_BYTES: u64 = 64 * 1024;
/// Largest file a hook may write (inside its private `/tmp`).
pub const HOOK_MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Longest deny reason kept from a hook, in bytes.
pub const MAX_HOOK_REASON_BYTES: usize = 512;
/// Longest note a `post_tool_use` hook may add to a tool result, in bytes.
pub const MAX_HOOK_NOTE_BYTES: usize = 1024;
/// Longest tool result passed to a `post_tool_use` hook, in bytes.
pub const MAX_HOOK_RESULT_BYTES: usize = 16 * 1024;
/// Most hooks one source (the configuration or a workspace) may declare.
pub const MAX_HOOKS: usize = 256;
/// Workspace hooks file, relative to the workspace root.
pub const WORKSPACE_HOOKS_FILE: &str = ".starlings/hooks.toml";
/// Largest workspace hooks file read, in bytes.
pub const MAX_WORKSPACE_HOOKS_FILE_BYTES: u64 = 64 * 1024;
/// Text that introduces a `post_tool_use` note in a tool result.
pub const HOOK_NOTE_MARKER: &str = "[hook note";

/// Where a hook runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    /// After the gate's earlier stages admitted a tool call, before approval is asked for.
    PreToolUse,
    /// A tool call the model asked for is starting, before the gate decides.
    ToolStart,
    /// After an admitted tool call ran.
    PostToolUse,
    /// A tool call was refused or failed.
    ToolError,
    /// Before the model is asked for the next step of a turn.
    PreLlmCall,
    /// The model answered a step of a turn.
    PostLlmCall,
    /// A model call failed after its retries.
    LlmError,
    /// Before each request to a provider, retries included.
    PreProviderRequest,
    /// A provider answered a request.
    PostProviderRequest,
    /// A request to a provider failed.
    ProviderRequestError,
    /// Before a call to the auxiliary model (summaries).
    PreAuxiliaryCall,
    /// The auxiliary model answered or failed.
    PostAuxiliaryCall,
    /// A turn is waiting for its token window.
    RateLimited,
    /// The first text of a reply arrived.
    StreamStart,
    /// A piece of reply text arrived.
    StreamDelta,
    /// A streamed reply ended.
    StreamEnd,
    /// A user message was submitted, before the turn starts.
    UserPromptSubmit,
    /// A turn starts.
    TurnStart,
    /// A turn finished (not when it pauses).
    TurnEnd,
    /// A turn paused for an answer or an approval.
    TurnPaused,
    /// A paused turn continues.
    TurnResumed,
    /// A turn was cancelled.
    TurnInterrupted,
    /// A message sent during a turn reached the model.
    SteeringApplied,
    /// Before the first turn of a conversation.
    SessionStart,
    /// A conversation was created or opened by a client.
    SessionOpen,
    /// A conversation's agent was stopped.
    SessionEnd,
    /// A client replaced its conversation with a new one.
    SessionReset,
    /// A conversation was forked.
    SessionFork,
    /// A conversation's agent was killed.
    SessionDelete,
    /// The conversation is about to be compacted.
    PreCompact,
    /// The conversation was compacted.
    PostCompact,
    /// A tool call is waiting for an approval.
    ApprovalRequested,
    /// An approval was answered.
    ApprovalResolved,
    /// The agent asked the user a question.
    QuestionAsked,
    /// A question was answered.
    QuestionAnswered,
    /// A sub-agent was started.
    SubagentStart,
    /// A sub-agent was stopped.
    SubagentStop,
    /// A skill was loaded into a turn.
    SkillLoaded,
    /// A memory entry was written.
    MemoryWrite,
    /// The messaging gateway started.
    GatewayStartup,
    /// A message arrived at the gateway, before pairing and dispatch.
    PreGatewayDispatch,
    /// A gateway message passed pairing and the allow-list.
    PostGatewayAdmission,
    /// The gateway sent a reply.
    GatewayMessageSent,
    /// A scheduled job ran.
    JobRun,
    /// A board task was claimed.
    TaskClaimed,
    /// A board task was completed.
    TaskCompleted,
    /// A board task was blocked.
    TaskBlocked,
    /// Before an audio file is transcribed.
    PreTranscription,
}

/// What a hook's reply can do for an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookPower {
    /// Deny, failing closed (`pre_tool_use`).
    Gate,
    /// Deny or add context; a failed hook is ignored unless it is declared
    /// `fail_closed`.
    Decide,
    /// Add a bounded note to a tool result.
    Note,
    /// Nothing: observe only.
    Observe,
}

impl HookEvent {
    /// Every event, in documentation order.
    pub const ALL: [Self; 48] = [
        Self::PreToolUse,
        Self::ToolStart,
        Self::PostToolUse,
        Self::ToolError,
        Self::PreLlmCall,
        Self::PostLlmCall,
        Self::LlmError,
        Self::PreProviderRequest,
        Self::PostProviderRequest,
        Self::ProviderRequestError,
        Self::PreAuxiliaryCall,
        Self::PostAuxiliaryCall,
        Self::RateLimited,
        Self::StreamStart,
        Self::StreamDelta,
        Self::StreamEnd,
        Self::UserPromptSubmit,
        Self::TurnStart,
        Self::TurnEnd,
        Self::TurnPaused,
        Self::TurnResumed,
        Self::TurnInterrupted,
        Self::SteeringApplied,
        Self::SessionStart,
        Self::SessionOpen,
        Self::SessionEnd,
        Self::SessionReset,
        Self::SessionFork,
        Self::SessionDelete,
        Self::PreCompact,
        Self::PostCompact,
        Self::ApprovalRequested,
        Self::ApprovalResolved,
        Self::QuestionAsked,
        Self::QuestionAnswered,
        Self::SubagentStart,
        Self::SubagentStop,
        Self::SkillLoaded,
        Self::MemoryWrite,
        Self::GatewayStartup,
        Self::PreGatewayDispatch,
        Self::PostGatewayAdmission,
        Self::GatewayMessageSent,
        Self::JobRun,
        Self::TaskClaimed,
        Self::TaskCompleted,
        Self::TaskBlocked,
        Self::PreTranscription,
    ];

    /// The event name used in configuration, on the wire and in receipts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreToolUse => "pre_tool_use",
            Self::ToolStart => "tool_start",
            Self::PostToolUse => "post_tool_use",
            Self::ToolError => "tool_error",
            Self::PreLlmCall => "pre_llm_call",
            Self::PostLlmCall => "post_llm_call",
            Self::LlmError => "llm_error",
            Self::PreProviderRequest => "pre_provider_request",
            Self::PostProviderRequest => "post_provider_request",
            Self::ProviderRequestError => "provider_request_error",
            Self::PreAuxiliaryCall => "pre_auxiliary_call",
            Self::PostAuxiliaryCall => "post_auxiliary_call",
            Self::RateLimited => "rate_limited",
            Self::StreamStart => "stream_start",
            Self::StreamDelta => "stream_delta",
            Self::StreamEnd => "stream_end",
            Self::UserPromptSubmit => "user_prompt_submit",
            Self::TurnStart => "turn_start",
            Self::TurnEnd => "turn_end",
            Self::TurnPaused => "turn_paused",
            Self::TurnResumed => "turn_resumed",
            Self::TurnInterrupted => "turn_interrupted",
            Self::SteeringApplied => "steering_applied",
            Self::SessionStart => "session_start",
            Self::SessionOpen => "session_open",
            Self::SessionEnd => "session_end",
            Self::SessionReset => "session_reset",
            Self::SessionFork => "session_fork",
            Self::SessionDelete => "session_delete",
            Self::PreCompact => "pre_compact",
            Self::PostCompact => "post_compact",
            Self::ApprovalRequested => "approval_requested",
            Self::ApprovalResolved => "approval_resolved",
            Self::QuestionAsked => "question_asked",
            Self::QuestionAnswered => "question_answered",
            Self::SubagentStart => "subagent_start",
            Self::SubagentStop => "subagent_stop",
            Self::SkillLoaded => "skill_loaded",
            Self::MemoryWrite => "memory_write",
            Self::GatewayStartup => "gateway_startup",
            Self::PreGatewayDispatch => "pre_gateway_dispatch",
            Self::PostGatewayAdmission => "post_gateway_admission",
            Self::GatewayMessageSent => "gateway_message_sent",
            Self::JobRun => "job_run",
            Self::TaskClaimed => "task_claimed",
            Self::TaskCompleted => "task_completed",
            Self::TaskBlocked => "task_blocked",
            Self::PreTranscription => "pre_transcription",
        }
    }

    /// The event named `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|event| event.as_str() == name)
    }

    /// The part of the system the event belongs to.
    pub fn family(self) -> &'static str {
        match self {
            Self::PreToolUse => "tool",
            Self::ToolStart => "tool",
            Self::PostToolUse => "tool",
            Self::ToolError => "tool",
            Self::PreLlmCall => "model",
            Self::PostLlmCall => "model",
            Self::LlmError => "model",
            Self::PreProviderRequest => "model",
            Self::PostProviderRequest => "model",
            Self::ProviderRequestError => "model",
            Self::PreAuxiliaryCall => "model",
            Self::PostAuxiliaryCall => "model",
            Self::RateLimited => "model",
            Self::StreamStart => "stream",
            Self::StreamDelta => "stream",
            Self::StreamEnd => "stream",
            Self::UserPromptSubmit => "turn",
            Self::TurnStart => "turn",
            Self::TurnEnd => "turn",
            Self::TurnPaused => "turn",
            Self::TurnResumed => "turn",
            Self::TurnInterrupted => "turn",
            Self::SteeringApplied => "turn",
            Self::SessionStart => "session",
            Self::SessionOpen => "session",
            Self::SessionEnd => "session",
            Self::SessionReset => "session",
            Self::SessionFork => "session",
            Self::SessionDelete => "session",
            Self::PreCompact => "context",
            Self::PostCompact => "context",
            Self::ApprovalRequested => "approval",
            Self::ApprovalResolved => "approval",
            Self::QuestionAsked => "approval",
            Self::QuestionAnswered => "approval",
            Self::SubagentStart => "subagent",
            Self::SubagentStop => "subagent",
            Self::SkillLoaded => "skill",
            Self::MemoryWrite => "memory",
            Self::GatewayStartup => "gateway",
            Self::PreGatewayDispatch => "gateway",
            Self::PostGatewayAdmission => "gateway",
            Self::GatewayMessageSent => "gateway",
            Self::JobRun => "gateway",
            Self::TaskClaimed => "task",
            Self::TaskCompleted => "task",
            Self::TaskBlocked => "task",
            Self::PreTranscription => "voice",
        }
    }

    /// When the event fires, in one sentence.
    pub fn summary(self) -> &'static str {
        match self {
            Self::PreToolUse => "After the gate's earlier stages admitted a tool call, before approval is asked for.",
            Self::ToolStart => "A tool call the model asked for is starting, before the gate decides.",
            Self::PostToolUse => "After an admitted tool call ran.",
            Self::ToolError => "A tool call was refused or failed.",
            Self::PreLlmCall => "Before the model is asked for the next step of a turn.",
            Self::PostLlmCall => "The model answered a step of a turn.",
            Self::LlmError => "A model call failed after its retries.",
            Self::PreProviderRequest => "Before each request to a provider, retries included.",
            Self::PostProviderRequest => "A provider answered a request.",
            Self::ProviderRequestError => "A request to a provider failed.",
            Self::PreAuxiliaryCall => "Before a call to the auxiliary model (summaries).",
            Self::PostAuxiliaryCall => "The auxiliary model answered or failed.",
            Self::RateLimited => "A turn is waiting for its token window.",
            Self::StreamStart => "The first text of a reply arrived.",
            Self::StreamDelta => "A piece of reply text arrived.",
            Self::StreamEnd => "A streamed reply ended.",
            Self::UserPromptSubmit => "A user message was submitted, before the turn starts.",
            Self::TurnStart => "A turn starts.",
            Self::TurnEnd => "A turn finished (not when it pauses).",
            Self::TurnPaused => "A turn paused for an answer or an approval.",
            Self::TurnResumed => "A paused turn continues.",
            Self::TurnInterrupted => "A turn was cancelled.",
            Self::SteeringApplied => "A message sent during a turn reached the model.",
            Self::SessionStart => "Before the first turn of a conversation.",
            Self::SessionOpen => "A conversation was created or opened by a client.",
            Self::SessionEnd => "A conversation's agent was stopped.",
            Self::SessionReset => "A client replaced its conversation with a new one.",
            Self::SessionFork => "A conversation was forked.",
            Self::SessionDelete => "A conversation's agent was killed.",
            Self::PreCompact => "The conversation is about to be compacted.",
            Self::PostCompact => "The conversation was compacted.",
            Self::ApprovalRequested => "A tool call is waiting for an approval.",
            Self::ApprovalResolved => "An approval was answered.",
            Self::QuestionAsked => "The agent asked the user a question.",
            Self::QuestionAnswered => "A question was answered.",
            Self::SubagentStart => "A sub-agent was started.",
            Self::SubagentStop => "A sub-agent was stopped.",
            Self::SkillLoaded => "A skill was loaded into a turn.",
            Self::MemoryWrite => "A memory entry was written.",
            Self::GatewayStartup => "The messaging gateway started.",
            Self::PreGatewayDispatch => "A message arrived at the gateway, before pairing and dispatch.",
            Self::PostGatewayAdmission => "A gateway message passed pairing and the allow-list.",
            Self::GatewayMessageSent => "The gateway sent a reply.",
            Self::JobRun => "A scheduled job ran.",
            Self::TaskClaimed => "A board task was claimed.",
            Self::TaskCompleted => "A board task was completed.",
            Self::TaskBlocked => "A board task was blocked.",
            Self::PreTranscription => "Before an audio file is transcribed.",
        }
    }

    /// What a reply can do.
    pub fn power(self) -> HookPower {
        match self {
            Self::PreToolUse => HookPower::Gate,
            Self::PostToolUse => HookPower::Note,
            Self::UserPromptSubmit | Self::PreGatewayDispatch => HookPower::Decide,
            _ => HookPower::Observe,
        }
    }

    /// Whether the turn waits for the event's hooks when a hook does not say
    /// (`blocking`). Events whose reply is used always wait.
    pub fn blocks_by_default(self) -> bool {
        self.power() != HookPower::Observe || matches!(self, Self::TurnEnd | Self::SessionStart)
    }

    /// Whether the event carries a tool name a `tool` matcher can select.
    pub fn is_tool_event(self) -> bool {
        matches!(
            self,
            Self::PreToolUse
                | Self::ToolStart
                | Self::PostToolUse
                | Self::ToolError
                | Self::ApprovalRequested
        )
    }

    fn bit(self) -> u64 {
        1 << (self as u8)
    }
}

/// Who configured a hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookSource {
    /// The operator's configuration file (`[[hooks]]`).
    Operator,
    /// The agent's workspace (`.starlings/hooks.toml`), honoured only when
    /// the operator allows workspace hooks.
    Workspace,
}

impl HookSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Workspace => "workspace",
        }
    }
}

/// One hook as written in `[[hooks]]` (configuration) or in a workspace
/// hooks file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookSpec {
    /// Name shown in receipts, audit records and denial messages. Defaults
    /// to `<source>-<index>`. Letters, digits, `-`, `_` and `.` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// When the hook runs.
    pub event: HookEvent,
    /// Tool-name matcher for `pre_tool_use` and `post_tool_use`: an exact
    /// name, or a pattern where `*` matches any run of characters (for
    /// example `mcp__github__*`). It is matched against the tool name only,
    /// never the arguments. Absent: every tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Instead of `command`: an `http://` or `https://` address the event is
    /// sent to as a JSON `POST`. The reply body is read like a program's
    /// standard output. Operator hooks only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Extra request headers of a `url` hook (for example `Authorization`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub headers: std::collections::BTreeMap<String, String>,
    /// Whether the turn waits for the hook. Default: yes for events whose
    /// reply is used and for `turn_end` and `session_start`, no for the
    /// other observe-only events. A hook whose reply is used always waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking: Option<bool>,
    /// For `user_prompt_submit` and `pre_gateway_dispatch`: treat a hook that
    /// fails as a denial. Default false. `pre_tool_use` always fails closed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fail_closed: bool,
    /// For `pre_tool_use` and `post_tool_use`: the hook may reply with
    /// changed `arguments` (before the call) or a changed `result` (after
    /// it). Changed arguments go through the whole gate again, approval
    /// included. Operator and plugin hooks only. Default false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewrite: bool,
    /// Program and arguments, executed by argv (no shell). An operator hook's
    /// program is an absolute path (bound read-only into the sandbox) or a
    /// bare name found on the sandbox `PATH`. A workspace hook's program may
    /// also be a path relative to the workspace. Empty for a `url` hook.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Wall-clock limit in milliseconds (1 to [`MAX_HOOK_TIMEOUT_MS`]).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Extra host paths the hook may read (bound read-only at the same
    /// path), for example the directory of a script. Operator hooks only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_paths: Vec<PathBuf>,
}

impl HookSpec {
    /// A hook that runs `command` for `event`, with the defaults.
    pub fn program(event: HookEvent, command: Vec<String>) -> Self {
        Self {
            name: None,
            event,
            tool: None,
            url: None,
            headers: Default::default(),
            blocking: None,
            fail_closed: false,
            rewrite: false,
            command,
            timeout_ms: DEFAULT_HOOK_TIMEOUT_MS,
            read_only_paths: Vec::new(),
        }
    }

    /// A hook that posts `event` to `url`, with the defaults.
    pub fn http(event: HookEvent, url: impl Into<String>) -> Self {
        Self {
            url: Some(url.into()),
            ..Self::program(event, Vec::new())
        }
    }
}

fn default_timeout_ms() -> u64 {
    DEFAULT_HOOK_TIMEOUT_MS
}

/// How one hook run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookOutcome {
    /// A `pre_tool_use` hook raised no objection.
    Allow,
    /// A `pre_tool_use` hook denied the call.
    Deny,
    /// The hook ran and replied; nothing to act on.
    Ok,
    /// A `post_tool_use` hook added a note to the result.
    Note,
    /// A `rewrite` hook changed the call's arguments or result.
    Rewrite,
    /// The hook could not be run, timed out, exited non-zero, or replied
    /// with malformed output. For `pre_tool_use` the call was denied.
    Error,
}

impl HookOutcome {
    /// Name used in receipts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Ok => "ok",
            Self::Note => "note",
            Self::Rewrite => "rewrite",
            Self::Error => "error",
        }
    }
}

/// The record of one hook run, kept in the tool-call receipt (tool events)
/// or the run receipt (turn events).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookRun {
    /// Hook name.
    pub hook: String,
    /// Event the hook ran for.
    pub event: HookEvent,
    /// Who configured it.
    pub source: HookSource,
    /// How it ended.
    pub outcome: HookOutcome,
    /// Deny reason or failure, bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Wall-clock time of the run.
    pub duration_ms: u64,
}

/// One hook program launch, as handed to a [`HookRunner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookInvocation {
    /// The agent whose turn the hook runs in; its workspace is bound
    /// read-only.
    pub agent_id: AgentId,
    /// Program, resolved inside the sandbox.
    pub program: String,
    /// Arguments, passed verbatim.
    pub arguments: Vec<String>,
    /// The JSON event, written to standard input.
    pub stdin: Vec<u8>,
    /// Wall-clock limit.
    pub timeout: Duration,
    /// Host paths bound read-only at the same path (validated).
    pub readonly_paths: Vec<PathBuf>,
}

/// What a hook program produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookProcessOutput {
    /// Standard output, UTF-8.
    pub stdout: String,
    /// Exit status; `None` when the program was killed by a signal.
    pub exit_code: Option<i32>,
}

/// Runs hook programs. The kernel's runner is [`SandboxHookRunner`];
/// in-process embedders and tests may supply another confinement.
#[async_trait::async_trait]
pub trait HookRunner: Send + Sync {
    /// Run one hook program to completion.
    async fn run(&self, invocation: &HookInvocation) -> Result<HookProcessOutput, String>;
    /// Host path of the agent's workspace, for workspace hooks.
    fn workspace_dir(&self, agent_id: AgentId) -> Option<PathBuf>;
}

/// The kernel's hook runner: the native process sandbox of the agent's
/// sandbox manager ([`crate::sandbox::SandboxManagerImpl::run_hook_process`]).
pub struct SandboxHookRunner {
    sandbox: Arc<crate::sandbox::SandboxManagerImpl>,
}

impl SandboxHookRunner {
    /// Run hooks through `sandbox`.
    pub fn new(sandbox: Arc<crate::sandbox::SandboxManagerImpl>) -> Self {
        Self { sandbox }
    }
}

#[async_trait::async_trait]
impl HookRunner for SandboxHookRunner {
    async fn run(&self, invocation: &HookInvocation) -> Result<HookProcessOutput, String> {
        self.sandbox.run_hook_process(invocation).await
    }

    fn workspace_dir(&self, agent_id: AgentId) -> Option<PathBuf> {
        self.sandbox.workspace_dir_for_agent(agent_id)
    }
}

/// A validated hook, ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedHook {
    name: String,
    event: HookEvent,
    matcher: Option<String>,
    program: String,
    arguments: Vec<String>,
    timeout: Duration,
    readonly_paths: Vec<PathBuf>,
    source: HookSource,
    url: Option<String>,
    headers: Vec<(String, String)>,
    blocking: bool,
    fail_closed: bool,
    rewrite: bool,
}

impl ResolvedHook {
    fn matches(&self, event: HookEvent, tool: Option<&str>) -> bool {
        if self.event != event {
            return false;
        }
        match (&self.matcher, tool) {
            (None, _) => true,
            (Some(pattern), Some(tool)) => tool_matches(pattern, tool),
            (Some(_), None) => false,
        }
    }
}

/// Whether `pattern` (an exact tool name, or one with `*` wildcards that
/// match any run of characters) matches `tool`. Only the name is matched.
pub fn tool_matches(pattern: &str, tool: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let tool: Vec<char> = tool.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while t < tool.len() {
        if p < pattern.len() && pattern[p] != '*' && pattern[p] == tool[t] {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|character| *character == '*')
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn valid_matcher(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.len() <= 256
        && pattern
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '*'))
}

impl HookSpec {
    fn resolve(&self, source: HookSource, index: usize) -> Result<ResolvedHook, String> {
        let name = match &self.name {
            Some(name) if valid_name(name) => name.clone(),
            Some(name) => {
                return Err(format!(
                    "hook name {name:?} must be 1-64 letters, digits, '-', '_' or '.'"
                ))
            }
            None => format!("{}-{index}", source.as_str()),
        };
        let context = |problem: String| format!("hook '{name}': {problem}");
        if !(1..=MAX_HOOK_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(context(format!(
                "timeout_ms must be between 1 and {MAX_HOOK_TIMEOUT_MS}"
            )));
        }
        if let Some(pattern) = &self.tool {
            if !self.event.is_tool_event() {
                return Err(context(format!(
                    "a tool matcher only applies to events that carry a tool name, not {}",
                    self.event.as_str()
                )));
            }
            if !valid_matcher(pattern) {
                return Err(context(format!(
                    "tool matcher {pattern:?} must be a tool name, optionally with '*' wildcards"
                )));
            }
        }
        let extras = |url: Option<String>| ResolvedHook {
            name: name.clone(),
            event: self.event,
            matcher: self.tool.clone(),
            program: String::new(),
            arguments: Vec::new(),
            timeout: Duration::from_millis(self.timeout_ms),
            readonly_paths: Vec::new(),
            source,
            url,
            headers: self
                .headers
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            blocking: self.event.power() != HookPower::Observe
                || self.blocking.unwrap_or(self.event.blocks_by_default()),
            fail_closed: self.fail_closed,
            rewrite: self.rewrite,
        };
        if self.rewrite && !matches!(self.event, HookEvent::PreToolUse | HookEvent::PostToolUse) {
            return Err(context(
                "rewrite applies only to pre_tool_use and post_tool_use".into(),
            ));
        }
        if self.rewrite && source == HookSource::Workspace {
            return Err(context("a workspace hook cannot rewrite calls".into()));
        }
        if let Some(url) = &self.url {
            if !self.command.is_empty() {
                return Err(context("set either command or url, not both".into()));
            }
            if source == HookSource::Workspace {
                return Err(context("a workspace hook cannot name a url".into()));
            }
            if !self.read_only_paths.is_empty() {
                return Err(context("read_only_paths only apply to a command".into()));
            }
            let valid = reqwest::Url::parse(url).is_ok_and(|parsed| {
                matches!(parsed.scheme(), "http" | "https") && parsed.has_host()
            });
            if !valid {
                return Err(context(format!(
                    "url {url:?} must be an http or https address"
                )));
            }
            if self.headers.iter().any(|(key, value)| {
                reqwest::header::HeaderName::from_bytes(key.as_bytes()).is_err()
                    || reqwest::header::HeaderValue::from_str(value).is_err()
            }) {
                return Err(context(
                    "headers must be valid HTTP header names and values".into(),
                ));
            }
            return Ok(extras(Some(url.clone())));
        }
        if !self.headers.is_empty() {
            return Err(context("headers only apply to a url hook".into()));
        }
        let Some((program, arguments)) = self.command.split_first() else {
            return Err(context("command (or url) must name a program".into()));
        };
        if self.command.len() > 64
            || self
                .command
                .iter()
                .any(|part| part.len() > 4096 || part.contains('\0'))
        {
            return Err(context(
                "command may have at most 64 parts of at most 4096 bytes, without NUL".into(),
            ));
        }
        if program.is_empty() {
            return Err(context("command must name a program".into()));
        }
        let mut readonly_paths = Vec::new();
        let program_path = Path::new(program);
        let program = match source {
            HookSource::Operator => {
                if program_path.is_absolute() {
                    let canonical = std::fs::canonicalize(program_path).map_err(|error| {
                        context(format!("program {program} cannot be resolved: {error}"))
                    })?;
                    if !canonical.is_file() {
                        return Err(context(format!("program {program} is not a file")));
                    }
                    readonly_paths.push(canonical.clone());
                    canonical.to_string_lossy().into_owned()
                } else if program.contains('/') || program.contains('\\') {
                    return Err(context(format!(
                        "program {program} must be an absolute path or a bare name on the sandbox PATH"
                    )));
                } else {
                    program.clone()
                }
            }
            HookSource::Workspace => {
                if !self.read_only_paths.is_empty() {
                    return Err(context(
                        "a workspace hook cannot ask for read_only_paths".into(),
                    ));
                }
                if program_path
                    .components()
                    .any(|component| matches!(component, Component::ParentDir))
                {
                    return Err(context(format!("program {program} may not contain '..'")));
                }
                program.clone()
            }
        };
        for path in &self.read_only_paths {
            if !path.is_absolute() {
                return Err(context(format!(
                    "read_only_paths entry {} must be absolute",
                    path.display()
                )));
            }
            let canonical = std::fs::canonicalize(path).map_err(|error| {
                context(format!(
                    "read_only_paths entry {} cannot be resolved: {error}",
                    path.display()
                ))
            })?;
            if canonical.parent().is_none() {
                return Err(context("read_only_paths may not contain '/'".into()));
            }
            readonly_paths.push(canonical);
        }
        Ok(ResolvedHook {
            program,
            arguments: arguments.to_vec(),
            readonly_paths,
            ..extras(None)
        })
    }
}

fn resolve_all(specs: &[HookSpec], source: HookSource) -> Result<Vec<ResolvedHook>, String> {
    if specs.len() > MAX_HOOKS {
        return Err(format!("at most {MAX_HOOKS} hooks may be configured"));
    }
    let hooks = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| spec.resolve(source, index))
        .collect::<Result<Vec<_>, _>>()?;
    for (index, hook) in hooks.iter().enumerate() {
        if hooks[..index].iter().any(|other| other.name == hook.name) {
            return Err(format!("hook name '{}' is used more than once", hook.name));
        }
    }
    Ok(hooks)
}

/// Validate operator hook declarations without building a manager (for
/// configuration checks).
pub fn validate_hooks(specs: &[HookSpec]) -> Result<(), String> {
    resolve_all(specs, HookSource::Operator).map(|_| ())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceHooksFile {
    #[serde(default)]
    hooks: Vec<HookSpec>,
}

/// Read and validate a workspace's hooks file. `Ok(empty)` when there is
/// none. A symbolic link at `.starlings` or at the file is refused rather
/// than followed, and parse errors never quote the file.
fn load_workspace_hooks(workspace: &Path) -> Result<Vec<ResolvedHook>, String> {
    let directory = workspace.join(".starlings");
    match std::fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("workspace hooks unreadable: {error}")),
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => return Err("workspace .starlings is not a directory".into()),
    }
    let file = workspace.join(WORKSPACE_HOOKS_FILE);
    let metadata = match std::fs::symlink_metadata(&file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("workspace hooks unreadable: {error}")),
        Ok(metadata) => metadata,
    };
    if !metadata.file_type().is_file() {
        return Err(format!("{WORKSPACE_HOOKS_FILE} is not a regular file"));
    }
    if metadata.len() > MAX_WORKSPACE_HOOKS_FILE_BYTES {
        return Err(format!(
            "{WORKSPACE_HOOKS_FILE} is larger than {MAX_WORKSPACE_HOOKS_FILE_BYTES} bytes"
        ));
    }
    let text = std::fs::read_to_string(&file)
        .map_err(|_| format!("{WORKSPACE_HOOKS_FILE} is not readable UTF-8"))?;
    let parsed: WorkspaceHooksFile = toml::from_str(&text)
        .map_err(|error| format!("{WORKSPACE_HOOKS_FILE} is invalid: {}", error.message()))?;
    resolve_all(&parsed.hooks, HookSource::Workspace)
}

/// Where a hook runs: the agent and, when known, the conversation (thread)
/// and tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookContext {
    /// The agent whose turn it is.
    pub agent_id: AgentId,
    /// The agent's gate PID, for audit records (0 when unknown).
    pub pid: u64,
    /// Conversation id.
    pub thread_id: Option<String>,
    /// Provider-assigned tool-call id.
    pub call_id: Option<String>,
}

impl HookContext {
    /// A context for `agent_id`, filling the thread and call from the
    /// current [`HookScope`] when one is entered.
    pub fn new(agent_id: AgentId, pid: u64) -> Self {
        let scope = HookScope::current();
        Self {
            agent_id,
            pid,
            thread_id: scope.as_ref().and_then(|scope| scope.thread_id.clone()),
            call_id: scope.and_then(|scope| scope.call_id.clone()),
        }
    }
}

/// A `pre_tool_use` hook's refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookDenial {
    /// The hook that denied (or failed, which denies).
    pub hook: String,
    /// Why, bounded.
    pub reason: String,
}

/// A note a `post_tool_use` hook added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookNote {
    /// The hook that wrote it.
    pub hook: String,
    /// The note, bounded.
    pub note: String,
}

impl HookNote {
    /// The note as appended to a user message by a `user_prompt_submit`
    /// hook, marked as hook output.
    pub fn render_context(&self) -> String {
        format!(
            "\n\n{HOOK_NOTE_MARKER} from '{}'; added by an operator hook, not written by the user]\n{}",
            self.hook, self.note
        )
    }

    /// The note as appended to a tool result: marked as hook output so
    /// neither the model nor a reader mistakes it for the tool's own.
    pub fn render(&self) -> String {
        format!(
            "\n\n{HOOK_NOTE_MARKER} from '{}'; added by an operator hook, not part of the tool output]\n{}",
            self.hook, self.note
        )
    }
}

/// Collects the hook runs of one tool call (or turn) so the executor can put
/// them in the receipt. Entered around the call with [`HookScope::enter`].
#[derive(Debug, Clone, Default)]
pub struct HookScope {
    thread_id: Option<String>,
    call_id: Option<String>,
    runs: Arc<Mutex<Vec<HookRun>>>,
}

tokio::task_local! {
    static HOOK_SCOPE: HookScope;
}

impl HookScope {
    /// A scope for one tool call in a conversation.
    pub fn new(thread_id: Option<String>, call_id: Option<String>) -> Self {
        Self {
            thread_id,
            call_id,
            runs: Arc::default(),
        }
    }

    /// Run `future` with this scope current.
    pub async fn enter<F: Future>(&self, future: F) -> F::Output {
        HOOK_SCOPE.scope(self.clone(), future).await
    }

    /// The runs recorded so far, removed from the scope.
    pub fn take_runs(&self) -> Vec<HookRun> {
        std::mem::take(&mut *self.runs.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn current() -> Option<Self> {
        HOOK_SCOPE.try_with(Clone::clone).ok()
    }

    fn record(&self, run: HookRun) {
        self.runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(run);
    }
}

/// Bound `text` to `max` bytes at a character boundary, replacing control
/// characters other than newline and tab.
fn bounded(text: &str, max: usize) -> String {
    let mut out = String::new();
    for character in text.trim().chars() {
        let character = if character.is_control() && character != '\n' && character != '\t' {
            ' '
        } else {
            character
        };
        if out.len() + character.len_utf8() > max {
            out.push('…');
            break;
        }
        out.push(character);
    }
    out
}

/// The hook subsystem: validated operator hooks, the workspace-hook switch,
/// the runner and the audit sink.
pub struct HookManager {
    operator: Vec<ResolvedHook>,
    /// One bit per event an operator hook listens to.
    listening: u64,
    allow_workspace: bool,
    runner: Arc<dyn HookRunner>,
    audit: Option<Arc<dyn crate::syscall_gate::AuditSink>>,
}

impl std::fmt::Debug for HookManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HookManager")
            .field("operator", &self.operator.len())
            .field("allow_workspace", &self.allow_workspace)
            .finish()
    }
}

impl HookManager {
    /// Validate `specs` (operator hooks) and build a manager that runs hooks
    /// with `runner`. `allow_workspace` honours `.starlings/hooks.toml`.
    pub fn new(
        specs: &[HookSpec],
        allow_workspace: bool,
        runner: Arc<dyn HookRunner>,
    ) -> Result<Self, String> {
        let operator = resolve_all(specs, HookSource::Operator)?;
        Ok(Self {
            listening: operator
                .iter()
                .fold(0, |bits, hook| bits | hook.event.bit()),
            operator,
            allow_workspace,
            runner,
            audit: None,
        })
    }

    /// Write every hook run to `sink` (the kernel's audit log).
    pub fn with_audit_sink(mut self, sink: Arc<dyn crate::syscall_gate::AuditSink>) -> Self {
        self.audit = Some(sink);
        self
    }

    /// Whether no hook can ever run: no operator hooks and workspace hooks
    /// disabled.
    pub fn is_inert(&self) -> bool {
        self.operator.is_empty() && !self.allow_workspace
    }

    /// Whether a hook may be configured for `event`. This is the check call
    /// sites make before building an event's details: one load and one
    /// mask test.
    pub fn listens(&self, event: HookEvent) -> bool {
        self.allow_workspace || self.listening & event.bit() != 0
    }

    /// The operator hooks as (name, event, tool matcher, target, waits).
    pub fn describe(&self) -> Vec<HookDescription> {
        self.operator
            .iter()
            .map(|hook| HookDescription {
                name: hook.name.clone(),
                event: hook.event,
                tool: hook.matcher.clone(),
                target: match &hook.url {
                    Some(url) => url.clone(),
                    None => std::iter::once(&hook.program)
                        .chain(&hook.arguments)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" "),
                },
                http: hook.url.is_some(),
                blocking: hook.blocking,
                timeout_ms: u64::try_from(hook.timeout.as_millis()).unwrap_or(u64::MAX),
            })
            .collect()
    }

    /// The hooks for `event` (and `tool`), operator hooks first. An invalid
    /// workspace hooks file is an error, which fails `pre_tool_use` closed.
    fn hooks_for(
        &self,
        agent_id: AgentId,
        event: HookEvent,
        tool: Option<&str>,
    ) -> Result<Vec<ResolvedHook>, String> {
        let mut hooks: Vec<ResolvedHook> = self
            .operator
            .iter()
            .filter(|hook| hook.matches(event, tool))
            .cloned()
            .collect();
        if self.allow_workspace {
            if let Some(workspace) = self.runner.workspace_dir(agent_id) {
                hooks.extend(
                    load_workspace_hooks(&workspace)?
                        .into_iter()
                        .filter(|hook| hook.matches(event, tool)),
                );
            }
        }
        Ok(hooks)
    }

    fn record(&self, context: &HookContext, run: &HookRun, tool: Option<&str>, denied: bool) {
        tracing::info!(
            target: "starlings::hooks",
            agent = %context.agent_id,
            hook = %run.hook,
            event = run.event.as_str(),
            outcome = run.outcome.as_str(),
            duration_ms = run.duration_ms,
            "hook ran"
        );
        if let Some(sink) = &self.audit {
            sink.audit(crate::syscall_gate::AuditEvent {
                agent: context.agent_id,
                pid: context.pid,
                tool: format!("hook:{}", run.hook),
                action: HOOK_AUDIT_ACTION,
                resource: crate::resources::opaque_identity(
                    format!("{}:{}", run.event.as_str(), tool.unwrap_or_default()).as_bytes(),
                ),
                decision: if denied {
                    crate::syscall_gate::AuditDecision::Denied
                } else {
                    crate::syscall_gate::AuditDecision::Allowed
                },
            });
        }
        if let Some(scope) = HookScope::current() {
            scope.record(run.clone());
        }
    }

    /// Run one hook and return the reply object or the failure.
    async fn invoke(
        &self,
        hook: &ResolvedHook,
        context: &HookContext,
        mut event: serde_json::Value,
    ) -> (
        u64,
        Result<serde_json::Map<String, serde_json::Value>, String>,
    ) {
        if let Some(object) = event.as_object_mut() {
            object.insert("hook".into(), hook.name.clone().into());
            object.insert("event".into(), hook.event.as_str().into());
            object.insert("agent_id".into(), context.agent_id.to_string().into());
            object.insert(
                "thread_id".into(),
                context
                    .thread_id
                    .clone()
                    .map_or(serde_json::Value::Null, Into::into),
            );
        }
        if let Some(url) = &hook.url {
            let started = Instant::now();
            let reply = post_event(url, &hook.headers, &event, hook.timeout).await;
            return (
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                reply,
            );
        }
        let invocation = HookInvocation {
            agent_id: context.agent_id,
            program: hook.program.clone(),
            arguments: hook.arguments.clone(),
            stdin: serde_json::to_vec(&event).unwrap_or_default(),
            timeout: hook.timeout,
            readonly_paths: hook.readonly_paths.clone(),
        };
        let started = Instant::now();
        // The sandbox enforces the timeout itself; this bound also covers a
        // runner that does not.
        let outcome = tokio::time::timeout(
            hook.timeout + Duration::from_millis(250),
            self.runner.run(&invocation),
        )
        .await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let reply = match outcome {
            Err(_) => Err(format!("timed out after {} ms", hook.timeout.as_millis())),
            Ok(Err(error)) => Err(bounded(&error, MAX_HOOK_REASON_BYTES)),
            Ok(Ok(output)) if output.exit_code != Some(0) => Err(match output.exit_code {
                Some(code) => format!("exited with status {code}"),
                None => "was killed by a signal".to_string(),
            }),
            Ok(Ok(output)) => parse_reply(&output.stdout),
        };
        (duration_ms, reply)
    }

    /// Run the hooks of `event`: those that wait are run in order and their
    /// runs returned; the others run in the background, in order, and are
    /// only audited. Failures are recorded and otherwise ignored. Call
    /// [`listens`](Self::listens) first to skip building `details`.
    pub async fn emit(
        self: &Arc<Self>,
        context: &HookContext,
        event_kind: HookEvent,
        tool: Option<&str>,
        details: serde_json::Value,
    ) -> Vec<HookRun> {
        if !self.listens(event_kind) {
            return Vec::new();
        }
        let hooks = match self.hooks_for(context.agent_id, event_kind, tool) {
            Ok(hooks) => hooks,
            Err(error) => {
                return self
                    .record_load_failure(context, event_kind, &error)
                    .into_iter()
                    .collect()
            }
        };
        let (waiting, background): (Vec<_>, Vec<_>) =
            hooks.into_iter().partition(|hook| hook.blocking);
        if !background.is_empty() {
            let (manager, context, details) = (Arc::clone(self), context.clone(), details.clone());
            let tool = tool.map(str::to_string);
            tokio::spawn(async move {
                for hook in background {
                    manager
                        .run_observer(&hook, &context, tool.as_deref(), details.clone())
                        .await;
                }
            });
        }
        let mut runs = Vec::new();
        for hook in waiting {
            runs.push(
                self.run_observer(&hook, context, tool, details.clone())
                    .await,
            );
        }
        runs
    }

    /// Run every hook of `event` (matching `tool`) now, waiting for each,
    /// and return the runs with what each replied. For `starlings hooks
    /// test`: nothing is decided from the replies.
    pub async fn run_all(
        &self,
        context: &HookContext,
        event_kind: HookEvent,
        tool: Option<&str>,
        details: serde_json::Value,
    ) -> Result<Vec<(HookRun, Option<serde_json::Value>)>, String> {
        let mut runs = Vec::new();
        for hook in self.hooks_for(context.agent_id, event_kind, tool)? {
            let (duration_ms, reply) = self.invoke(&hook, context, details.clone()).await;
            let run = HookRun {
                hook: hook.name.clone(),
                event: event_kind,
                source: hook.source,
                outcome: if reply.is_ok() {
                    HookOutcome::Ok
                } else {
                    HookOutcome::Error
                },
                detail: reply.as_ref().err().cloned(),
                duration_ms,
            };
            self.record(context, &run, tool, false);
            runs.push((run, reply.ok().map(serde_json::Value::Object)));
        }
        Ok(runs)
    }

    async fn run_observer(
        &self,
        hook: &ResolvedHook,
        context: &HookContext,
        tool: Option<&str>,
        details: serde_json::Value,
    ) -> HookRun {
        let (duration_ms, reply) = self.invoke(hook, context, details).await;
        let run = HookRun {
            hook: hook.name.clone(),
            event: hook.event,
            source: hook.source,
            outcome: if reply.is_ok() {
                HookOutcome::Ok
            } else {
                HookOutcome::Error
            },
            detail: reply.err(),
            duration_ms,
        };
        self.record(context, &run, tool, false);
        run
    }

    /// Run the hooks of an event whose reply can refuse or add context
    /// (`user_prompt_submit`, `pre_gateway_dispatch`), in order, stopping at
    /// the first denial. A reply `{"decision":"deny","reason":"..."}` denies;
    /// `{"context":"..."}` adds a bounded note. A hook that fails is ignored
    /// unless it is declared `fail_closed`.
    pub async fn decide(
        &self,
        context: &HookContext,
        event_kind: HookEvent,
        details: serde_json::Value,
    ) -> HookVerdict {
        let mut verdict = HookVerdict::default();
        if !self.listens(event_kind) {
            return verdict;
        }
        let hooks = match self.hooks_for(context.agent_id, event_kind, None) {
            Ok(hooks) => hooks,
            Err(error) => {
                verdict
                    .runs
                    .extend(self.record_load_failure(context, event_kind, &error));
                return verdict;
            }
        };
        for hook in hooks {
            let (duration_ms, reply) = self.invoke(&hook, context, details.clone()).await;
            let (outcome, detail, denied) = match reply {
                Err(failure) if hook.fail_closed => {
                    let reason = format!("hook failed ({failure}); it is declared fail_closed");
                    (HookOutcome::Error, Some(reason), true)
                }
                Err(failure) => (HookOutcome::Error, Some(failure), false),
                Ok(object) => {
                    if let Some(note) = object
                        .get("context")
                        .and_then(|value| value.as_str())
                        .filter(|note| !note.trim().is_empty())
                    {
                        verdict.context.push(HookNote {
                            hook: hook.name.clone(),
                            note: bounded(note, MAX_HOOK_NOTE_BYTES),
                        });
                    }
                    if object.get("decision").and_then(|value| value.as_str()) == Some("deny") {
                        let reason = object
                            .get("reason")
                            .and_then(|value| value.as_str())
                            .map(|reason| bounded(reason, MAX_HOOK_REASON_BYTES))
                            .filter(|reason| !reason.is_empty())
                            .unwrap_or_else(|| "denied by hook".to_string());
                        (HookOutcome::Deny, Some(reason), true)
                    } else {
                        (HookOutcome::Ok, None, false)
                    }
                }
            };
            let run = HookRun {
                hook: hook.name.clone(),
                event: event_kind,
                source: hook.source,
                outcome,
                detail: detail.clone(),
                duration_ms,
            };
            self.record(context, &run, None, denied);
            verdict.runs.push(run);
            if denied {
                verdict.denial = Some(HookDenial {
                    hook: hook.name,
                    reason: detail.unwrap_or_default(),
                });
                break;
            }
        }
        verdict
    }

    /// Whether a `rewrite` hook may change calls of `tool` (operator and
    /// plugin hooks; workspace hooks cannot rewrite).
    pub fn rewrites(&self, tool: &str) -> bool {
        self.operator.iter().any(|hook| {
            hook.rewrite
                && hook.event == HookEvent::PreToolUse
                && hook
                    .matcher
                    .as_deref()
                    .is_none_or(|pattern| tool_matches(pattern, tool))
        })
    }

    /// Run the `pre_tool_use` hooks that match `tool`, in order, stopping at
    /// the first denial. `Ok(())` means no hook objected; it grants nothing.
    /// Any failure denies (fail closed).
    pub async fn pre_tool_use(
        &self,
        context: &HookContext,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<(), HookDenial> {
        self.pre_tool_use_rewriting(context, tool, arguments)
            .await
            .map(|_| ())
    }

    /// [`pre_tool_use`](Self::pre_tool_use), returning the arguments a
    /// `rewrite` hook replaced (`None` when none did). Each later hook sees
    /// the arguments as rewritten so far. The caller puts a rewritten call
    /// through the whole gate again.
    pub async fn pre_tool_use_rewriting(
        &self,
        context: &HookContext,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, HookDenial> {
        let mut rewritten: Option<serde_json::Value> = None;
        let hooks = self
            .hooks_for(context.agent_id, HookEvent::PreToolUse, Some(tool))
            .map_err(|error| HookDenial {
                hook: "workspace".into(),
                reason: format!(
                    "workspace hooks could not be loaded ({}); pre_tool_use hooks fail closed",
                    bounded(&error, MAX_HOOK_REASON_BYTES)
                ),
            })?;
        for hook in hooks {
            let event = serde_json::json!({
                "tool": tool,
                "arguments": rewritten.as_ref().unwrap_or(arguments),
                "call_id": context.call_id,
                "may_rewrite": hook.rewrite,
            });
            let (duration_ms, reply) = self.invoke(&hook, context, event).await;
            let mut changed = false;
            let verdict = match reply {
                Err(failure) => Err((
                    HookOutcome::Error,
                    format!("hook failed ({failure}); pre_tool_use hooks fail closed"),
                )),
                Ok(object) => match object.get("decision").and_then(|value| value.as_str()) {
                    Some("allow") => match object.get("arguments") {
                        None | Some(serde_json::Value::Null) => Ok(()),
                        Some(new) if hook.rewrite && new.is_object() => {
                            changed = rewritten.as_ref().unwrap_or(arguments) != new;
                            rewritten = Some(new.clone());
                            Ok(())
                        }
                        Some(_) if hook.rewrite => Err((
                            HookOutcome::Error,
                            "hook reply 'arguments' is not an object; pre_tool_use hooks fail closed".to_string(),
                        )),
                        Some(_) => Err((
                            HookOutcome::Error,
                            "hook replied with arguments but may not rewrite calls (set rewrite = true); pre_tool_use hooks fail closed".to_string(),
                        )),
                    },
                    Some("deny") => Err((
                        HookOutcome::Deny,
                        object
                            .get("reason")
                            .and_then(|value| value.as_str())
                            .map(|reason| bounded(reason, MAX_HOOK_REASON_BYTES))
                            .filter(|reason| !reason.is_empty())
                            .unwrap_or_else(|| "denied by hook".to_string()),
                    )),
                    _ => Err((
                        HookOutcome::Error,
                        "hook reply has no valid decision (\"allow\" or \"deny\"); pre_tool_use hooks fail closed".to_string(),
                    )),
                },
            };
            let run = HookRun {
                hook: hook.name.clone(),
                event: HookEvent::PreToolUse,
                source: hook.source,
                outcome: if verdict.is_ok() {
                    if changed {
                        HookOutcome::Rewrite
                    } else {
                        HookOutcome::Allow
                    }
                } else {
                    verdict.as_ref().err().map_or(HookOutcome::Error, |e| e.0)
                },
                detail: verdict.as_ref().err().map(|(_, reason)| reason.clone()),
                duration_ms,
            };
            self.record(context, &run, Some(tool), verdict.is_err());
            if let Err((_, reason)) = verdict {
                return Err(HookDenial {
                    hook: hook.name,
                    reason,
                });
            }
        }
        Ok(rewritten.filter(|new| new != arguments))
    }

    /// Run the `post_tool_use` hooks that match `tool` and return their
    /// notes. Failures are recorded and otherwise ignored.
    pub async fn post_tool_use(
        &self,
        context: &HookContext,
        tool: &str,
        arguments: &serde_json::Value,
        result: &str,
        failure: Option<&str>,
    ) -> Vec<HookNote> {
        self.post_tool_use_rewriting(context, tool, arguments, result, failure)
            .await
            .0
    }

    /// [`post_tool_use`](Self::post_tool_use), also returning the result a
    /// `rewrite` hook replaced (`None` when none did). Each later hook sees
    /// the result as rewritten so far.
    pub async fn post_tool_use_rewriting(
        &self,
        context: &HookContext,
        tool: &str,
        arguments: &serde_json::Value,
        result: &str,
        failure: Option<&str>,
    ) -> (Vec<HookNote>, Option<String>) {
        let mut rewritten: Option<String> = None;
        let hooks = match self.hooks_for(context.agent_id, HookEvent::PostToolUse, Some(tool)) {
            Ok(hooks) => hooks,
            Err(error) => {
                self.record_load_failure(context, HookEvent::PostToolUse, &error);
                return (Vec::new(), None);
            }
        };
        let mut notes = Vec::new();
        for hook in hooks {
            let event = serde_json::json!({
                "tool": tool,
                "arguments": arguments,
                "call_id": context.call_id,
                "result": bounded(rewritten.as_deref().unwrap_or(result), MAX_HOOK_RESULT_BYTES),
                "failure": failure,
                "may_rewrite": hook.rewrite,
            });
            let (duration_ms, reply) = self.invoke(&hook, context, event).await;
            let replaced = match (&reply, hook.rewrite) {
                (Ok(object), true) => object
                    .get("result")
                    .and_then(|value| value.as_str())
                    .map(|text| bounded(text, MAX_HOOK_RESULT_BYTES)),
                _ => None,
            };
            let (outcome, detail) = match reply {
                Err(failure) => (HookOutcome::Error, Some(failure)),
                Ok(object) if !hook.rewrite && object.get("result").is_some() => (
                    HookOutcome::Error,
                    Some("hook replied with a result but may not rewrite calls (set rewrite = true); ignored".to_string()),
                ),
                Ok(_) if replaced.is_some() => {
                    rewritten = replaced;
                    (HookOutcome::Rewrite, None)
                }
                Ok(object) => match object.get("note") {
                    None | Some(serde_json::Value::Null) => (HookOutcome::Ok, None),
                    Some(serde_json::Value::String(note)) if !note.trim().is_empty() => {
                        notes.push(HookNote {
                            hook: hook.name.clone(),
                            note: bounded(note, MAX_HOOK_NOTE_BYTES),
                        });
                        (HookOutcome::Note, None)
                    }
                    Some(serde_json::Value::String(_)) => (HookOutcome::Ok, None),
                    Some(_) => (
                        HookOutcome::Error,
                        Some("hook reply 'note' is not a string; ignored".to_string()),
                    ),
                },
            };
            let run = HookRun {
                hook: hook.name.clone(),
                event: HookEvent::PostToolUse,
                source: hook.source,
                outcome,
                detail,
                duration_ms,
            };
            self.record(context, &run, Some(tool), false);
        }
        (notes, rewritten.filter(|new| new != result))
    }

    /// Run the hooks of a turn-level event (`turn_end`, `session_start`)
    /// and return their runs. Failures are recorded and otherwise ignored.
    pub async fn observe(
        &self,
        context: &HookContext,
        event_kind: HookEvent,
        details: serde_json::Value,
    ) -> Vec<HookRun> {
        let hooks = match self.hooks_for(context.agent_id, event_kind, None) {
            Ok(hooks) => hooks,
            Err(error) => {
                return self
                    .record_load_failure(context, event_kind, &error)
                    .into_iter()
                    .collect()
            }
        };
        let mut runs = Vec::new();
        for hook in hooks {
            runs.push(
                self.run_observer(&hook, context, None, details.clone())
                    .await,
            );
        }
        runs
    }

    fn record_load_failure(
        &self,
        context: &HookContext,
        event: HookEvent,
        error: &str,
    ) -> Option<HookRun> {
        let run = HookRun {
            hook: "workspace".into(),
            event,
            source: HookSource::Workspace,
            outcome: HookOutcome::Error,
            detail: Some(bounded(error, MAX_HOOK_REASON_BYTES)),
            duration_ms: 0,
        };
        self.record(context, &run, None, false);
        Some(run)
    }
}

/// One configured operator hook, for listings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HookDescription {
    /// Hook name.
    pub name: String,
    /// Event it runs for.
    pub event: HookEvent,
    /// Tool matcher, when it has one.
    pub tool: Option<String>,
    /// The program and its arguments, or the address.
    pub target: String,
    /// Whether the target is an address.
    pub http: bool,
    /// Whether the turn waits for it.
    pub blocking: bool,
    /// Its time limit.
    pub timeout_ms: u64,
}

/// What the hooks of a deciding event said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookVerdict {
    /// The refusal, when a hook denied.
    pub denial: Option<HookDenial>,
    /// Notes the hooks added.
    pub context: Vec<HookNote>,
    /// Every run.
    pub runs: Vec<HookRun>,
}

/// A hook's reply: one JSON object, or nothing at all (an empty object).
fn parse_reply(text: &str) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(serde_json::Map::new());
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Object(object)) => Ok(object),
        _ => Err("replied with output that is not one JSON object".to_string()),
    }
}

/// Send `event` to a `url` hook and read its reply.
async fn post_event(
    url: &str,
    headers: &[(String, String)],
    event: &serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(reqwest::Client::new);
    let mut request = client.post(url).timeout(timeout).json(event);
    for (key, value) in headers {
        request = request.header(key, value);
    }
    let response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            format!("timed out after {} ms", timeout.as_millis())
        } else {
            "the address could not be reached".to_string()
        }
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("answered with status {}", status.as_u16()));
    }
    let body = response
        .bytes()
        .await
        .map_err(|_| "the reply could not be read".to_string())?;
    if body.len() as u64 > HOOK_MAX_OUTPUT_BYTES {
        return Err("the reply is too large".to_string());
    }
    parse_reply(&String::from_utf8_lossy(&body))
}

impl crate::AgentKernelImpl {
    /// The hook manager when a hook may be configured for `event`.
    pub fn hooks_for_event(&self, event: HookEvent) -> Option<Arc<HookManager>> {
        self.tool_registry
            .hook_manager()
            .filter(|hooks| hooks.listens(event))
    }

    /// Fire an observe-only event for `agent_id` (nil for none). `details`
    /// is built only when a hook listens.
    pub async fn emit_hook(
        &self,
        agent_id: AgentId,
        event: HookEvent,
        details: impl FnOnce() -> serde_json::Value,
    ) -> Vec<HookRun> {
        let Some(hooks) = self.hooks_for_event(event) else {
            return Vec::new();
        };
        let details = details();
        let context = self.hook_context(agent_id);
        hooks.emit(&context, event, None, details).await
    }

    /// Ask the hooks of a deciding event (see [`HookManager::decide`]).
    pub async fn decide_hook(
        &self,
        agent_id: AgentId,
        event: HookEvent,
        details: impl FnOnce() -> serde_json::Value,
    ) -> HookVerdict {
        let Some(hooks) = self.hooks_for_event(event) else {
            return HookVerdict::default();
        };
        let context = self.hook_context(agent_id);
        hooks.decide(&context, event, details()).await
    }

    /// The hooks of an agent that ended: `subagent_stop` (on the parent)
    /// for a sub-agent, `session_end` for a stop and `session_delete` for a
    /// kill of any other agent.
    pub(crate) async fn agent_end_hooks(
        &self,
        agent_id: AgentId,
        parent: Option<AgentId>,
        how: &'static str,
        ended: bool,
    ) {
        if !ended {
            return;
        }
        match parent {
            Some(parent) => {
                self.emit_hook(
                    parent,
                    HookEvent::SubagentStop,
                    || serde_json::json!({ "child_id": agent_id.to_string(), "how": how }),
                )
                .await;
            }
            None => {
                let event = if how == "killed" {
                    HookEvent::SessionDelete
                } else {
                    HookEvent::SessionEnd
                };
                self.emit_hook(agent_id, event, || serde_json::json!({ "how": how }))
                    .await;
            }
        }
    }

    fn hook_context(&self, agent_id: AgentId) -> HookContext {
        HookContext {
            agent_id,
            pid: self.syscall_gate.pid_of(agent_id).unwrap_or(0),
            thread_id: None,
            call_id: None,
        }
    }
}

/// Action label of hook runs in the audit log.
pub const HOOK_AUDIT_ACTION: &str = "hook";

#[cfg(test)]
mod tests {
    use super::*;

    /// A runner that answers in-process, so the hook protocol can be tested
    /// on every platform. The sandboxed runner is tested in
    /// `crates/kernel/tests/hooks_sandbox.rs` where bubblewrap is available.
    type ReplyFn = dyn Fn(&HookInvocation) -> Result<HookProcessOutput, String> + Send + Sync;

    struct ScriptedRunner {
        reply: Box<ReplyFn>,
        delay: Duration,
        calls: Mutex<Vec<HookInvocation>>,
        workspace: Option<PathBuf>,
    }

    impl ScriptedRunner {
        fn new(
            reply: impl Fn(&HookInvocation) -> Result<HookProcessOutput, String> + Send + Sync + 'static,
        ) -> Self {
            Self {
                reply: Box::new(reply),
                delay: Duration::ZERO,
                calls: Mutex::default(),
                workspace: None,
            }
        }

        fn stdout(text: &str) -> Result<HookProcessOutput, String> {
            Ok(HookProcessOutput {
                stdout: text.to_string(),
                exit_code: Some(0),
            })
        }
    }

    #[async_trait::async_trait]
    impl HookRunner for ScriptedRunner {
        async fn run(&self, invocation: &HookInvocation) -> Result<HookProcessOutput, String> {
            self.calls.lock().unwrap().push(invocation.clone());
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            (self.reply)(invocation)
        }

        fn workspace_dir(&self, _agent_id: AgentId) -> Option<PathBuf> {
            self.workspace.clone()
        }
    }

    fn spec(event: HookEvent, tool: Option<&str>, name: &str) -> HookSpec {
        HookSpec {
            name: Some(name.into()),
            event,
            tool: tool.map(str::to_string),
            url: None,
            headers: Default::default(),
            blocking: None,
            fail_closed: false,
            rewrite: false,
            command: vec!["hook-program".into()],
            timeout_ms: 1_000,
            read_only_paths: Vec::new(),
        }
    }

    fn context() -> HookContext {
        HookContext {
            agent_id: uuid::Uuid::new_v4(),
            pid: 7,
            thread_id: Some("thread-1".into()),
            call_id: Some("call-1".into()),
        }
    }

    #[test]
    fn matcher_is_exact_or_glob_on_the_name_only() {
        assert!(tool_matches("write_file", "write_file"));
        assert!(!tool_matches("write_file", "write_file_bytes"));
        assert!(!tool_matches("write_file", "rewrite_file"));
        assert!(tool_matches("mcp__github__*", "mcp__github__create_issue"));
        assert!(!tool_matches("mcp__github__*", "mcp__gitlab__create_issue"));
        assert!(tool_matches("*_file", "read_file"));
        assert!(tool_matches("*", "anything"));
        assert!(tool_matches("a*b*c", "aXXbYYc"));
        assert!(!tool_matches("a*b*c", "aXXbYY"));
    }

    #[tokio::test]
    async fn only_matching_hooks_run_and_operator_hooks_come_first() {
        let runner = Arc::new(ScriptedRunner::new(|_| {
            ScriptedRunner::stdout(r#"{"decision":"allow"}"#)
        }));
        let manager = HookManager::new(
            &[
                spec(HookEvent::PreToolUse, Some("write_file"), "exact"),
                spec(HookEvent::PreToolUse, Some("mcp__github__*"), "github"),
                spec(HookEvent::PreToolUse, None, "every-tool"),
                spec(HookEvent::PostToolUse, Some("write_file"), "post"),
            ],
            false,
            runner.clone(),
        )
        .unwrap();
        let scope = HookScope::new(None, None);
        scope
            .enter(manager.pre_tool_use(&context(), "write_file", &serde_json::json!({})))
            .await
            .unwrap();
        let ran: Vec<String> = scope.take_runs().into_iter().map(|run| run.hook).collect();
        assert_eq!(ran, vec!["exact", "every-tool"]);
        scope
            .enter(manager.pre_tool_use(
                &context(),
                "mcp__github__create_issue",
                &serde_json::json!({}),
            ))
            .await
            .unwrap();
        let ran: Vec<String> = scope.take_runs().into_iter().map(|run| run.hook).collect();
        assert_eq!(ran, vec!["github", "every-tool"]);
    }

    #[tokio::test]
    async fn deny_carries_the_reason_and_stops_later_hooks() {
        let runner = Arc::new(ScriptedRunner::new(|invocation| {
            let event: serde_json::Value = serde_json::from_slice(&invocation.stdin).unwrap();
            assert_eq!(event["event"], "pre_tool_use");
            assert_eq!(event["tool"], "run_command");
            assert_eq!(event["thread_id"], "thread-1");
            assert_eq!(event["call_id"], "call-1");
            assert_eq!(event["arguments"]["command"], "rm");
            ScriptedRunner::stdout(r#"{"decision":"deny","reason":"rm is not allowed here"}"#)
        }));
        let manager = HookManager::new(
            &[
                spec(HookEvent::PreToolUse, None, "first"),
                spec(HookEvent::PreToolUse, None, "second"),
            ],
            false,
            runner.clone(),
        )
        .unwrap();
        let denial = manager
            .pre_tool_use(
                &context(),
                "run_command",
                &serde_json::json!({"command": "rm", "args": ["-rf", "x"]}),
            )
            .await
            .unwrap_err();
        assert_eq!(denial.hook, "first");
        assert_eq!(denial.reason, "rm is not allowed here");
        assert_eq!(runner.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn malformed_failed_or_widening_replies_fail_closed() {
        for reply in [
            ScriptedRunner::stdout("not json"),
            ScriptedRunner::stdout(r#"["allow"]"#),
            ScriptedRunner::stdout(r#"{"decision":"approve"}"#),
            ScriptedRunner::stdout(r#"{"decision":"allow_and_skip_approval"}"#),
            ScriptedRunner::stdout(""),
            Ok(HookProcessOutput {
                stdout: r#"{"decision":"allow"}"#.into(),
                exit_code: Some(1),
            }),
            Err("process sandbox unavailable".to_string()),
        ] {
            let reply = std::sync::Mutex::new(Some(reply));
            let runner = Arc::new(ScriptedRunner::new(move |_| {
                reply.lock().unwrap().take().unwrap()
            }));
            let manager =
                HookManager::new(&[spec(HookEvent::PreToolUse, None, "h")], false, runner).unwrap();
            let scope = HookScope::new(None, None);
            let denial = scope
                .enter(manager.pre_tool_use(&context(), "write_file", &serde_json::json!({})))
                .await
                .unwrap_err();
            assert!(denial.reason.contains("fail closed"), "{}", denial.reason);
            let runs = scope.take_runs();
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].outcome, HookOutcome::Error);
        }
    }

    #[tokio::test]
    async fn a_hook_that_outlives_its_timeout_fails_closed() {
        let mut runner = ScriptedRunner::new(|_| ScriptedRunner::stdout(r#"{"decision":"allow"}"#));
        runner.delay = Duration::from_secs(5);
        let mut slow = spec(HookEvent::PreToolUse, None, "slow");
        slow.timeout_ms = 50;
        let manager = HookManager::new(&[slow], false, Arc::new(runner)).unwrap();
        let started = Instant::now();
        let denial = manager
            .pre_tool_use(&context(), "write_file", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(denial.reason.contains("timed out"), "{}", denial.reason);
    }

    #[tokio::test]
    async fn post_hook_notes_are_bounded_and_marked() {
        let long = "x".repeat(10 * MAX_HOOK_NOTE_BYTES);
        let runner = Arc::new(ScriptedRunner::new(move |invocation| {
            let event: serde_json::Value = serde_json::from_slice(&invocation.stdin).unwrap();
            assert_eq!(event["event"], "post_tool_use");
            assert!(event["result"].as_str().unwrap().len() <= MAX_HOOK_RESULT_BYTES + 3);
            ScriptedRunner::stdout(&serde_json::json!({ "note": long }).to_string())
        }));
        let manager =
            HookManager::new(&[spec(HookEvent::PostToolUse, None, "lint")], false, runner).unwrap();
        let huge_result = "y".repeat(4 * MAX_HOOK_RESULT_BYTES);
        let notes = manager
            .post_tool_use(
                &context(),
                "write_file",
                &serde_json::json!({}),
                &huge_result,
                None,
            )
            .await;
        assert_eq!(notes.len(), 1);
        assert!(notes[0].note.len() <= MAX_HOOK_NOTE_BYTES + '…'.len_utf8());
        let rendered = notes[0].render();
        assert!(rendered.contains(HOOK_NOTE_MARKER));
        assert!(rendered.contains("not part of the tool output"));
    }

    #[tokio::test]
    async fn post_hook_failures_are_recorded_and_ignored() {
        let runner = Arc::new(ScriptedRunner::new(|_| ScriptedRunner::stdout("garbage")));
        let manager =
            HookManager::new(&[spec(HookEvent::PostToolUse, None, "p")], false, runner).unwrap();
        let scope = HookScope::new(None, None);
        let notes = scope
            .enter(manager.post_tool_use(
                &context(),
                "read_file",
                &serde_json::json!({}),
                "ok",
                None,
            ))
            .await;
        assert!(notes.is_empty());
        let runs = scope.take_runs();
        assert_eq!(runs[0].outcome, HookOutcome::Error);
    }

    #[tokio::test]
    async fn workspace_hooks_are_ignored_unless_the_operator_allows_them() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join(".starlings")).unwrap();
        std::fs::write(
            workspace.path().join(WORKSPACE_HOOKS_FILE),
            "[[hooks]]\nname = \"repo-deny\"\nevent = \"pre_tool_use\"\ncommand = [\"./deny.sh\"]\n",
        )
        .unwrap();
        for allowed in [false, true] {
            let mut runner = ScriptedRunner::new(|_| {
                ScriptedRunner::stdout(r#"{"decision":"deny","reason":"repo says no"}"#)
            });
            runner.workspace = Some(workspace.path().to_path_buf());
            let runner = Arc::new(runner);
            let manager = HookManager::new(&[], allowed, runner.clone()).unwrap();
            let verdict = manager
                .pre_tool_use(&context(), "write_file", &serde_json::json!({}))
                .await;
            if allowed {
                assert_eq!(verdict.unwrap_err().hook, "repo-deny");
                assert_eq!(runner.calls.lock().unwrap()[0].program, "./deny.sh");
            } else {
                assert!(verdict.is_ok());
                assert!(runner.calls.lock().unwrap().is_empty());
            }
        }
    }

    #[tokio::test]
    async fn workspace_hooks_cannot_bind_host_paths_and_bad_files_fail_closed() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join(".starlings")).unwrap();
        std::fs::write(
            workspace.path().join(WORKSPACE_HOOKS_FILE),
            "[[hooks]]\nevent = \"pre_tool_use\"\ncommand = [\"cat\"]\nread_only_paths = [\"/etc\"]\n",
        )
        .unwrap();
        let mut runner = ScriptedRunner::new(|_| ScriptedRunner::stdout(r#"{"decision":"allow"}"#));
        runner.workspace = Some(workspace.path().to_path_buf());
        let manager = HookManager::new(&[], true, Arc::new(runner)).unwrap();
        let denial = manager
            .pre_tool_use(&context(), "write_file", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(
            denial.reason.contains("read_only_paths"),
            "{}",
            denial.reason
        );
    }

    #[test]
    fn operator_declarations_are_validated() {
        let runner: Arc<dyn HookRunner> =
            Arc::new(ScriptedRunner::new(|_| ScriptedRunner::stdout("{}")));
        let mut relative = spec(HookEvent::PreToolUse, None, "r");
        relative.command = vec!["hooks/check".into()];
        let mut matcher_on_turn = spec(HookEvent::TurnEnd, Some("x"), "t");
        matcher_on_turn.command = vec!["true".into()];
        let mut too_slow = spec(HookEvent::PreToolUse, None, "s");
        too_slow.timeout_ms = MAX_HOOK_TIMEOUT_MS + 1;
        let mut empty = spec(HookEvent::PreToolUse, None, "e");
        empty.command.clear();
        for bad in [relative, matcher_on_turn, too_slow, empty] {
            assert!(HookManager::new(&[bad], false, runner.clone()).is_err());
        }
        let duplicate = [
            spec(HookEvent::PreToolUse, None, "same"),
            spec(HookEvent::PostToolUse, None, "same"),
        ];
        assert!(HookManager::new(&duplicate, false, runner.clone()).is_err());
        assert!(
            HookManager::new(&[spec(HookEvent::PreToolUse, None, "ok")], false, runner)
                .unwrap()
                .operator[0]
                .readonly_paths
                .is_empty()
        );
    }

    #[test]
    fn configuration_round_trips_through_toml() {
        let config = crate::config::Config {
            hooks: vec![spec(HookEvent::PreToolUse, Some("mcp__github__*"), "gh")],
            allow_workspace_hooks: true,
            ..Default::default()
        };
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("[[hooks]]"), "{text}");
        let back: crate::config::Config = toml::from_str(&text).unwrap();
        assert_eq!(back.hooks, config.hooks);
        assert!(back.allow_workspace_hooks);
        let unknown = text.replace("timeout_ms", "timeout_seconds");
        assert!(toml::from_str::<crate::config::Config>(&unknown).is_err());
    }

    #[tokio::test]
    async fn turn_events_receive_no_tool_and_failures_are_kept() {
        let runner = Arc::new(ScriptedRunner::new(|invocation| {
            let event: serde_json::Value = serde_json::from_slice(&invocation.stdin).unwrap();
            assert!(event.get("tool").is_none());
            if event["event"] == "turn_end" {
                Err("boom".into())
            } else {
                ScriptedRunner::stdout("{}")
            }
        }));
        let mut start = spec(HookEvent::SessionStart, None, "start");
        start.command = vec!["true".into()];
        let mut end = spec(HookEvent::TurnEnd, None, "end");
        end.command = vec!["true".into()];
        let manager = HookManager::new(&[start, end], false, runner).unwrap();
        let runs = manager
            .observe(&context(), HookEvent::SessionStart, serde_json::json!({}))
            .await;
        assert_eq!(runs[0].outcome, HookOutcome::Ok);
        let runs = manager
            .observe(
                &context(),
                HookEvent::TurnEnd,
                serde_json::json!({"outcome": "completed"}),
            )
            .await;
        assert_eq!(runs[0].outcome, HookOutcome::Error);
        assert_eq!(runs[0].detail.as_deref(), Some("boom"));
    }

    #[test]
    fn every_event_has_one_name_that_serde_agrees_with() {
        let mut names = std::collections::BTreeSet::new();
        for event in HookEvent::ALL {
            assert!(names.insert(event.as_str()), "{} twice", event.as_str());
            assert_eq!(
                serde_json::to_value(event).unwrap(),
                serde_json::json!(event.as_str())
            );
            assert_eq!(HookEvent::parse(event.as_str()), Some(event));
            assert!(!event.summary().is_empty() && !event.family().is_empty());
        }
        assert_eq!(names.len(), 48);
        assert_eq!(HookEvent::parse("no_such_event"), None);
        // Only pre_tool_use fails closed; two more events can refuse.
        let deciding: Vec<_> = HookEvent::ALL
            .into_iter()
            .filter(|event| matches!(event.power(), HookPower::Gate | HookPower::Decide))
            .map(HookEvent::as_str)
            .collect();
        assert_eq!(
            deciding,
            ["pre_tool_use", "user_prompt_submit", "pre_gateway_dispatch"]
        );
    }

    #[tokio::test]
    async fn an_event_nobody_listens_to_runs_nothing() {
        let runner = Arc::new(ScriptedRunner::new(|_| ScriptedRunner::stdout("{}")));
        let manager = Arc::new(
            HookManager::new(
                &[spec(HookEvent::PostLlmCall, None, "llm")],
                false,
                runner.clone(),
            )
            .unwrap(),
        );
        assert!(manager.listens(HookEvent::PostLlmCall));
        for event in HookEvent::ALL {
            if event != HookEvent::PostLlmCall {
                assert!(!manager.listens(event), "{}", event.as_str());
                assert!(manager
                    .emit(&context(), event, None, serde_json::json!({}))
                    .await
                    .is_empty());
            }
        }
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn observers_run_in_the_background_unless_they_are_blocking() {
        let runner = Arc::new(ScriptedRunner::new(|_| ScriptedRunner::stdout("")));
        let mut waits = spec(HookEvent::PreLlmCall, None, "waits");
        waits.blocking = Some(true);
        let manager = Arc::new(
            HookManager::new(
                &[spec(HookEvent::PreLlmCall, None, "background"), waits],
                false,
                runner.clone(),
            )
            .unwrap(),
        );
        let runs = manager
            .emit(
                &context(),
                HookEvent::PreLlmCall,
                None,
                serde_json::json!({"model": "m"}),
            )
            .await;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].hook, "waits");
        // An empty reply is "nothing to say", not a failure.
        assert_eq!(runs[0].outcome, HookOutcome::Ok);
        for _ in 0..200 {
            if runner.calls.lock().unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for call in calls.iter() {
            let event: serde_json::Value = serde_json::from_slice(&call.stdin).unwrap();
            assert_eq!(event["event"], "pre_llm_call");
            assert_eq!(event["model"], "m");
            assert_eq!(event["thread_id"], "thread-1");
        }
    }

    #[tokio::test]
    async fn turn_end_and_session_start_wait_unless_told_not_to() {
        let runner = Arc::new(ScriptedRunner::new(|_| ScriptedRunner::stdout("{}")));
        let mut background = spec(HookEvent::TurnEnd, None, "background");
        background.blocking = Some(false);
        let manager = Arc::new(
            HookManager::new(
                &[spec(HookEvent::TurnEnd, None, "waits"), background],
                false,
                runner,
            )
            .unwrap(),
        );
        let runs = manager
            .emit(&context(), HookEvent::TurnEnd, None, serde_json::json!({}))
            .await;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].hook, "waits");
    }

    #[tokio::test]
    async fn a_deciding_event_can_refuse_or_add_context_and_fails_open() {
        let runner = Arc::new(ScriptedRunner::new(|invocation| {
            match invocation.program.as_str() {
                "noter" => ScriptedRunner::stdout(r#"{"context":"ticket 42 is open"}"#),
                "broken" => Err("boom".into()),
                "approver" => ScriptedRunner::stdout(r#"{"decision":"approve"}"#),
                _ => ScriptedRunner::stdout(r#"{"decision":"deny","reason":"not now"}"#),
            }
        }));
        let with = |program: &str, name: &str| {
            let mut hook = spec(HookEvent::UserPromptSubmit, None, name);
            hook.command = vec![program.into()];
            hook
        };
        let manager = HookManager::new(
            &[
                with("noter", "noter"),
                with("broken", "broken"),
                with("approver", "approver"),
            ],
            false,
            runner.clone(),
        )
        .unwrap();
        let details = serde_json::json!({"prompt": "hello"});
        let verdict = manager
            .decide(&context(), HookEvent::UserPromptSubmit, details.clone())
            .await;
        assert_eq!(verdict.denial, None);
        assert_eq!(verdict.context.len(), 1);
        assert!(verdict.context[0]
            .render_context()
            .contains("not written by the user"));
        let outcomes: Vec<_> = verdict.runs.iter().map(|run| run.outcome).collect();
        assert_eq!(
            outcomes,
            [HookOutcome::Ok, HookOutcome::Error, HookOutcome::Ok]
        );

        let mut closed = with("broken", "broken");
        closed.fail_closed = true;
        let manager =
            HookManager::new(&[closed, with("noter", "noter")], false, runner.clone()).unwrap();
        let verdict = manager
            .decide(&context(), HookEvent::UserPromptSubmit, details.clone())
            .await;
        assert_eq!(verdict.denial.as_ref().unwrap().hook, "broken");
        assert_eq!(verdict.runs.len(), 1, "later hooks do not run");

        let manager = HookManager::new(&[with("denier", "denier")], false, runner).unwrap();
        let verdict = manager
            .decide(&context(), HookEvent::UserPromptSubmit, details)
            .await;
        assert_eq!(verdict.denial.unwrap().reason, "not now");
    }

    #[test]
    fn url_hooks_are_validated() {
        let ok = HookSpec::http(HookEvent::PostLlmCall, "https://hooks.example.com/llm");
        validate_hooks(std::slice::from_ref(&ok)).unwrap();
        let mut both = ok.clone();
        both.command = vec!["true".into()];
        assert!(validate_hooks(&[both]).unwrap_err().contains("not both"));
        for bad in ["file:///etc/passwd", "ftp://example.com/x", "not a url"] {
            let error = validate_hooks(&[HookSpec::http(HookEvent::TurnEnd, bad)]).unwrap_err();
            assert!(error.contains("http or https"), "{error}");
        }
        let mut headers = HookSpec::program(HookEvent::TurnEnd, vec!["true".into()]);
        headers.headers.insert("X-Key".into(), "v".into());
        assert!(validate_hooks(&[headers]).unwrap_err().contains("url hook"));
        assert!(resolve_all(&[ok], HookSource::Workspace)
            .unwrap_err()
            .contains("workspace hook cannot name a url"));
        let neither = HookSpec::program(HookEvent::TurnEnd, Vec::new());
        assert!(validate_hooks(&[neither]).is_err());
        let text = "event = \"stream_end\"\nurl = \"http://127.0.0.1:9/x\"\nblocking = true\n[headers]\nAuthorization = \"Bearer t\"\n";
        let parsed: HookSpec = toml::from_str(text).unwrap();
        assert_eq!(parsed.event, HookEvent::StreamEnd);
        assert_eq!(parsed.blocking, Some(true));
        validate_hooks(&[parsed]).unwrap();
    }

    #[tokio::test]
    async fn a_url_hook_posts_the_event_and_its_reply_is_read() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/gate"))
            .and(header("authorization", "Bearer secret"))
            .and(body_partial_json(serde_json::json!({
                "event": "pre_tool_use",
                "tool": "write_file",
                "hook": "remote",
            })))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"decision": "deny", "reason": "remote policy"}),
                ),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/observe"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/broken"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let runner = Arc::new(ScriptedRunner::new(|_| Err("no program runs".into())));
        let mut gate = HookSpec::http(HookEvent::PreToolUse, format!("{}/gate", server.uri()));
        gate.name = Some("remote".into());
        gate.headers
            .insert("Authorization".into(), "Bearer secret".into());
        let mut observe = HookSpec::http(HookEvent::TurnEnd, format!("{}/observe", server.uri()));
        observe.name = Some("observe".into());
        let mut broken = HookSpec::http(HookEvent::TurnEnd, format!("{}/broken", server.uri()));
        broken.name = Some("broken".into());
        let manager = HookManager::new(&[gate, observe, broken], false, runner.clone()).unwrap();
        let denial = manager
            .pre_tool_use(&context(), "write_file", &serde_json::json!({"path": "a"}))
            .await
            .unwrap_err();
        assert_eq!(denial.reason, "remote policy");
        let runs = manager
            .observe(&context(), HookEvent::TurnEnd, serde_json::json!({}))
            .await;
        assert_eq!(runs[0].outcome, HookOutcome::Ok);
        assert_eq!(runs[1].outcome, HookOutcome::Error);
        assert_eq!(runs[1].detail.as_deref(), Some("answered with status 500"));
        assert!(runner.calls.lock().unwrap().is_empty());
        let listed = manager.describe();
        assert!(listed[0].http && listed[0].target.ends_with("/gate"));
    }

    #[tokio::test]
    async fn a_tool_matcher_selects_the_other_tool_events() {
        let runner = Arc::new(ScriptedRunner::new(|_| ScriptedRunner::stdout("{}")));
        let mut error = spec(HookEvent::ToolError, Some("run_*"), "errors");
        error.blocking = Some(true);
        let manager = Arc::new(HookManager::new(&[error], false, runner).unwrap());
        let fire = |tool: &'static str| {
            let manager = Arc::clone(&manager);
            async move {
                manager
                    .emit(
                        &context(),
                        HookEvent::ToolError,
                        Some(tool),
                        serde_json::json!({"tool": tool}),
                    )
                    .await
                    .len()
            }
        };
        assert_eq!(fire("run_command").await, 1);
        assert_eq!(fire("read_file").await, 0);
        assert!(validate_hooks(&[spec(HookEvent::PostLlmCall, Some("x"), "bad")]).is_err());
    }
}
