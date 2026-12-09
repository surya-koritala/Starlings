//! Wire types of the Agent Client Protocol (ACP) as this agent speaks it.
//!
//! **Targeted specification: Agent Client Protocol, protocol version 1**
//! (the JSON-RPC 2.0 schema published at agentclientprotocol.com, method
//! names as of that schema: `initialize`, `session/new`, `session/load`,
//! `session/prompt`, `session/cancel`, `session/update`,
//! `session/request_permission`, `authenticate`, `session/set_mode`,
//! `session/set_config_option`), with the additions later schema releases
//! made behind capabilities: `session/list`, `session/resume`,
//! `session/fork`, `session/set_model` and `elicitation/create`.
//!
//! Every ACP type the agent reads or writes is defined in this one module so
//! that a schema change is a change here and nowhere else. The types were
//! written from the published schema and checked against acpx, a published
//! ACP client on the official TypeScript SDK (`scripts/acp_client_check.py`,
//! see `docs/ACP.md`). Unknown fields are ignored
//! on input and optional fields are omitted on output, which is what the
//! protocol asks of both sides.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The ACP protocol version this module implements.
pub const PROTOCOL_VERSION: u64 = 1;

/// JSON-RPC version string.
pub const JSONRPC: &str = "2.0";

/// Method names.
pub mod method {
    /// Client → agent: negotiate version and capabilities.
    pub const INITIALIZE: &str = "initialize";
    /// Client → agent: create a session.
    pub const SESSION_NEW: &str = "session/new";
    /// Client → agent: load an existing session.
    pub const SESSION_LOAD: &str = "session/load";
    /// Client → agent: send a user prompt; answered when the turn ends.
    pub const SESSION_PROMPT: &str = "session/prompt";
    /// Client → agent notification: cancel the session's running prompt.
    pub const SESSION_CANCEL: &str = "session/cancel";
    /// Agent → client notification: progress of the running prompt.
    pub const SESSION_UPDATE: &str = "session/update";
    /// Agent → client request: ask the user to permit a tool call.
    pub const SESSION_REQUEST_PERMISSION: &str = "session/request_permission";
    /// Client → agent: the user chose an authentication method.
    pub const AUTHENTICATE: &str = "authenticate";
    /// Client → agent: the stored sessions.
    pub const SESSION_LIST: &str = "session/list";
    /// Client → agent: attach to a stored session without a replay.
    pub const SESSION_RESUME: &str = "session/resume";
    /// Client → agent: copy a session into a new one.
    pub const SESSION_FORK: &str = "session/fork";
    /// Client → agent: change the session's mode.
    pub const SESSION_SET_MODE: &str = "session/set_mode";
    /// Client → agent: change the session's model.
    pub const SESSION_SET_MODEL: &str = "session/set_model";
    /// Client → agent: change one session option (mode or model).
    pub const SESSION_SET_CONFIG_OPTION: &str = "session/set_config_option";
    /// Agent → client request: ask the user a question as a form.
    pub const ELICITATION_CREATE: &str = "elicitation/create";
}

/// JSON-RPC error codes used by the agent.
pub mod error_code {
    /// The JSON could not be parsed.
    pub const PARSE_ERROR: i64 = -32700;
    /// Not a valid request object.
    pub const INVALID_REQUEST: i64 = -32600;
    /// Unknown method.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Invalid parameters.
    pub const INVALID_PARAMS: i64 = -32602;
    /// The agent failed.
    pub const INTERNAL_ERROR: i64 = -32603;
    /// No model provider is set up; authenticate first.
    pub const AUTH_REQUIRED: i64 = -32000;
}

/// A JSON-RPC message as read from the client: a request (id and method), a
/// notification (method only) or a response (id and result or error).
#[derive(Debug, Clone, Deserialize)]
pub struct Incoming {
    /// Request or response id.
    #[serde(default)]
    pub id: Option<Value>,
    /// Method of a request or notification.
    #[serde(default)]
    pub method: Option<String>,
    /// Parameters of a request or notification.
    #[serde(default)]
    pub params: Option<Value>,
    /// Result of a response.
    #[serde(default)]
    pub result: Option<Value>,
    /// Error of a response.
    #[serde(default)]
    pub error: Option<RpcError>,
}

/// A JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// Error code.
    pub code: i64,
    /// Short description.
    pub message: String,
    /// Extra detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// An error with a code and a message.
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

/// A JSON-RPC message the agent writes.
#[derive(Debug, Clone, Serialize)]
pub struct Outgoing {
    /// Always `"2.0"`.
    pub jsonrpc: &'static str,
    /// Id of a request or response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    /// Method of a request or notification.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<&'static str>,
    /// Parameters of a request or notification.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// Result of a response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error of a response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Outgoing {
    /// A successful response.
    pub fn result(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC,
            id: Some(id),
            method: None,
            params: None,
            result: Some(result),
            error: None,
        }
    }

    /// An error response.
    pub fn error(id: Value, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC,
            id: Some(id),
            method: None,
            params: None,
            result: None,
            error: Some(error),
        }
    }

    /// A notification.
    pub fn notification(method: &'static str, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC,
            id: None,
            method: Some(method),
            params: Some(params),
            result: None,
            error: None,
        }
    }

    /// A request from the agent to the client.
    pub fn request(id: Value, method: &'static str, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC,
            id: Some(id),
            method: Some(method),
            params: Some(params),
            result: None,
            error: None,
        }
    }
}

// ─── initialize ──────────────────────────────────────────────────────────────

/// Parameters of `initialize`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    /// The newest protocol version the client supports.
    #[serde(default)]
    pub protocol_version: u64,
    /// What the client can do; recorded, not used (this agent reads and
    /// writes files through the kernel's own gated tools).
    #[serde(default)]
    pub client_capabilities: Value,
}

/// Result of `initialize`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    /// The version the agent will speak.
    pub protocol_version: u64,
    /// What the agent can do.
    pub agent_capabilities: AgentCapabilities,
    /// Who the agent is.
    pub agent_info: AgentInfo,
    /// How a model provider can be set up from the client.
    pub auth_methods: Vec<AuthMethod>,
}

/// Name and version of the agent.
#[derive(Debug, Clone, Serialize)]
pub struct AgentInfo {
    /// Program name.
    pub name: &'static str,
    /// Display name.
    pub title: &'static str,
    /// Version.
    pub version: &'static str,
}

/// One way to set up the model provider.
#[derive(Debug, Clone, Serialize)]
pub struct AuthMethod {
    /// Id sent back in `authenticate`.
    pub id: &'static str,
    /// Label.
    pub name: String,
    /// What choosing it does.
    pub description: String,
    /// `terminal` for a method the client runs in a terminal; absent for
    /// one the agent handles itself.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    /// Arguments the client adds to the agent's own command to run a
    /// terminal method.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The same terminal command for clients that read it from metadata.
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

/// Parameters of `authenticate`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateParams {
    /// The chosen method.
    pub method_id: String,
}

/// Capabilities the agent declares.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    /// `session/load` is supported.
    pub load_session: bool,
    /// Content the agent accepts in a prompt.
    pub prompt_capabilities: PromptCapabilities,
    /// Session methods beyond new, load and prompt.
    pub session_capabilities: SessionCapabilities,
}

/// The optional session methods the agent serves; a method is supported
/// when its key is present.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SessionCapabilities {
    /// `session/list`.
    pub list: Empty,
    /// `session/resume`.
    pub resume: Empty,
    /// `session/fork`.
    pub fork: Empty,
}

/// `{}`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Empty {}

/// Prompt content the agent accepts beyond text and resource links.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptCapabilities {
    /// Image blocks.
    pub image: bool,
    /// Audio blocks.
    pub audio: bool,
    /// Embedded resources (`resource` blocks carrying text).
    pub embedded_context: bool,
}

// ─── sessions ────────────────────────────────────────────────────────────────

/// Parameters of `session/new`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionParams {
    /// Absolute working directory of the session.
    pub cwd: String,
    /// MCP servers the client offers. Not connected by this agent.
    #[serde(default)]
    pub mcp_servers: Vec<Value>,
}

/// Result of `session/new`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionResult {
    /// The session id (the Starlings thread id).
    pub session_id: String,
    /// Modes, models and options of the session.
    #[serde(flatten)]
    pub state: SessionState,
}

/// What the editor can switch in a session. Sent with every session the
/// client opens (`session/new`, `session/load`, `session/resume`,
/// `session/fork`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    /// The modes and the current one.
    pub modes: SessionModeState,
    /// The models and the current one, when a model is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<SessionModelState>,
    /// Mode and model again as select options, for clients that use
    /// `session/set_config_option`.
    pub config_options: Vec<ConfigOption>,
}

/// The modes of a session.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModeState {
    /// The mode prompts run in now.
    pub current_mode_id: String,
    /// Every mode.
    pub available_modes: Vec<SessionMode>,
}

/// One mode.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionMode {
    /// Id.
    pub id: &'static str,
    /// Label.
    pub name: &'static str,
    /// What prompts do in it.
    pub description: &'static str,
}

/// The models of a session.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModelState {
    /// The model in use.
    pub current_model_id: String,
    /// The models the provider reports, the current one included.
    pub available_models: Vec<ModelChoice>,
}

/// One model.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    /// The provider's id for it.
    pub model_id: String,
    /// Label.
    pub name: String,
}

/// A select option of a session (`mode` or `model`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOption {
    /// `mode` or `model`.
    pub id: &'static str,
    /// Label.
    pub name: &'static str,
    /// `mode` or `model`.
    pub category: &'static str,
    /// Always `select`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// The chosen value.
    pub current_value: String,
    /// The values to choose from.
    pub options: Vec<ConfigOptionValue>,
}

/// One value of a [`ConfigOption`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConfigOptionValue {
    /// Value sent back in `session/set_config_option`.
    pub value: String,
    /// Label.
    pub name: String,
}

/// Parameters of `session/set_mode`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModeParams {
    /// The session.
    pub session_id: String,
    /// The mode to switch to.
    pub mode_id: String,
}

/// Parameters of `session/set_model`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModelParams {
    /// The session.
    pub session_id: String,
    /// The model to switch to (`MODEL` or `PROVIDER:MODEL`).
    pub model_id: String,
}

/// Parameters of `session/set_config_option`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetConfigOptionParams {
    /// The session.
    pub session_id: String,
    /// `mode` or `model`.
    pub config_id: String,
    /// The value to set.
    pub value: String,
}

/// Parameters of `session/list`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsParams {
    /// Only sessions of this working directory.
    #[serde(default)]
    pub cwd: Option<String>,
}

/// Result of `session/list`.
#[derive(Debug, Clone, Serialize)]
pub struct ListSessionsResult {
    /// The stored sessions, newest first.
    pub sessions: Vec<SessionInfo>,
}

/// One stored session.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// The session id.
    pub session_id: String,
    /// Its working directory.
    pub cwd: String,
    /// Its first message.
    pub title: String,
    /// When it last changed (RFC 3339).
    pub updated_at: String,
}

/// Parameters of `session/resume` and `session/fork`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRefParams {
    /// The stored session.
    pub session_id: String,
}

/// Parameters of `session/load`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSessionParams {
    /// The session to load.
    pub session_id: String,
    /// Working directory; the session keeps the one it was created with.
    #[serde(default)]
    pub cwd: Option<String>,
    /// MCP servers the client offers. Not connected by this agent.
    #[serde(default)]
    pub mcp_servers: Vec<Value>,
}

/// Parameters of `session/prompt`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptParams {
    /// The session.
    pub session_id: String,
    /// The user's message.
    pub prompt: Vec<ContentBlock>,
}

/// Result of `session/prompt`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResult {
    /// Why the turn ended.
    pub stop_reason: StopReason,
}

/// Why a prompt turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The agent finished its answer.
    EndTurn,
    /// The model's output limit was reached.
    MaxTokens,
    /// The turn's request limit was reached.
    MaxTurnRequests,
    /// The model refused.
    Refusal,
    /// The client cancelled the turn.
    Cancelled,
}

/// Parameters of the `session/cancel` notification.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelParams {
    /// The session whose prompt to cancel.
    pub session_id: String,
}

// ─── content ─────────────────────────────────────────────────────────────────

/// A block of prompt or message content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Plain text.
    Text {
        /// The text.
        text: String,
    },
    /// A link to a resource the agent may read itself.
    ResourceLink {
        /// Where it is.
        uri: String,
        /// Display name.
        #[serde(default)]
        name: String,
    },
    /// A resource embedded in the prompt.
    Resource {
        /// The resource.
        resource: EmbeddedResource,
    },
    /// An image: PNG, JPEG, WebP or GIF, base64 in `data`.
    Image {
        /// MIME type.
        #[serde(default, rename = "mimeType")]
        mime_type: String,
        /// The bytes, base64.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        data: String,
    },
    /// Audio. Not accepted (`promptCapabilities.audio` is false).
    Audio {
        /// MIME type.
        #[serde(default, rename = "mimeType")]
        mime_type: String,
    },
}

impl ContentBlock {
    /// A text block.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }
}

/// The body of an embedded resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbeddedResource {
    /// Where it came from.
    pub uri: String,
    /// Its text, for a text resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Its bytes in base64, for a binary resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    /// MIME type.
    #[serde(default, rename = "mimeType", skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

// ─── session/update ──────────────────────────────────────────────────────────

/// Parameters of the `session/update` notification.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    /// The session.
    pub session_id: String,
    /// What happened.
    pub update: SessionUpdate,
}

/// One update of a running prompt.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub enum SessionUpdate {
    /// A piece of the user's message (history replay on `session/load`).
    UserMessageChunk {
        /// The piece.
        content: ContentBlock,
    },
    /// A piece of the agent's answer.
    AgentMessageChunk {
        /// The piece.
        content: ContentBlock,
    },
    /// A piece of the agent's reasoning or progress narration.
    AgentThoughtChunk {
        /// The piece.
        content: ContentBlock,
    },
    /// A tool call started.
    #[serde(rename_all = "camelCase")]
    ToolCall {
        /// Id of the call within the session.
        tool_call_id: String,
        /// Human-readable title.
        title: String,
        /// Category, for the client's icon.
        kind: ToolKind,
        /// Where the call stands.
        status: ToolCallStatus,
        /// The arguments, bounded and redacted by the kernel.
        #[serde(skip_serializing_if = "Option::is_none")]
        raw_input: Option<Value>,
    },
    /// A tool call changed.
    #[serde(rename_all = "camelCase")]
    ToolCallUpdate {
        /// Id of the call.
        tool_call_id: String,
        /// Where the call stands now.
        status: ToolCallStatus,
        /// What it produced (a bounded, redacted preview).
        #[serde(skip_serializing_if = "Vec::is_empty")]
        content: Vec<ToolCallContent>,
    },
    /// The agent's plan.
    Plan {
        /// The steps.
        entries: Vec<PlanEntry>,
    },
    /// The slash commands the agent understands in a prompt.
    #[serde(rename_all = "camelCase")]
    AvailableCommandsUpdate {
        /// The commands.
        available_commands: Vec<AvailableCommand>,
    },
    /// The session's mode changed.
    #[serde(rename_all = "camelCase")]
    CurrentModeUpdate {
        /// The mode prompts run in now.
        current_mode_id: String,
    },
    /// The session's options changed (mode or model).
    #[serde(rename_all = "camelCase")]
    ConfigOptionUpdate {
        /// Every option, with its current value.
        config_options: Vec<ConfigOption>,
    },
}

/// One slash command offered to the client.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AvailableCommand {
    /// Name, without the slash.
    pub name: String,
    /// What it does.
    pub description: String,
    /// What may follow the name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<AvailableCommandInput>,
}

/// The free text a command takes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AvailableCommandInput {
    /// Shown while the user types the argument.
    pub hint: String,
}

/// Category of a tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Reads files or data.
    Read,
    /// Changes files.
    Edit,
    /// Deletes files.
    Delete,
    /// Moves or renames files.
    Move,
    /// Searches.
    Search,
    /// Runs a command.
    Execute,
    /// Internal reasoning or planning.
    Think,
    /// Fetches from the network.
    Fetch,
    /// Anything else.
    Other,
}

/// Where a tool call stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    /// Not started (waiting for permission).
    Pending,
    /// Running.
    InProgress,
    /// Finished.
    Completed,
    /// Refused, denied or failed.
    Failed,
}

/// Output of a tool call.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolCallContent {
    /// Ordinary content.
    Content {
        /// The content.
        content: ContentBlock,
    },
}

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanEntry {
    /// What the step does.
    pub content: String,
    /// `high`, `medium` or `low`.
    pub priority: &'static str,
    /// `pending`, `in_progress` or `completed`.
    pub status: &'static str,
}

// ─── session/request_permission ──────────────────────────────────────────────

/// Parameters of `session/request_permission` (agent → client).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionParams {
    /// The session.
    pub session_id: String,
    /// The call that needs permission.
    pub tool_call: PermissionToolCall,
    /// The choices offered.
    pub options: Vec<PermissionOption>,
}

/// The tool call a permission request is about.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionToolCall {
    /// Id of the call.
    pub tool_call_id: String,
    /// Human-readable title.
    pub title: String,
    /// Category.
    pub kind: ToolKind,
    /// Always `pending`: nothing has run.
    pub status: ToolCallStatus,
    /// The arguments, bounded and redacted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    /// Extra text shown with the request (a plan's report).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<ToolCallContent>,
}

/// One choice of a permission request.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    /// Id returned by the client when chosen.
    pub option_id: String,
    /// Label.
    pub name: String,
    /// What choosing it means.
    pub kind: PermissionOptionKind,
}

/// What a permission option means.
///
/// There is no "reject always": a refusal is for one call. "Allow always"
/// is offered only where the server offers a session approval rule, and it
/// means that rule, for this session only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOptionKind {
    /// Allow this one call.
    AllowOnce,
    /// Allow this call and later calls the session rule covers.
    AllowAlways,
    /// Refuse this one call.
    RejectOnce,
}

/// Result of `session/request_permission`.
#[derive(Debug, Clone, Deserialize)]
pub struct RequestPermissionResult {
    /// What the user decided.
    pub outcome: PermissionOutcome,
}

/// The user's decision on a permission request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PermissionOutcome {
    /// The prompt was cancelled before the user decided.
    Cancelled,
    /// The user chose an option.
    #[serde(rename_all = "camelCase")]
    Selected {
        /// The chosen option's id.
        option_id: String,
    },
}

/// Parameters of `elicitation/create` (agent → client): one question with
/// one `answer` field.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationParams {
    /// The session.
    pub session_id: String,
    /// Always `form`.
    pub mode: &'static str,
    /// The question.
    pub message: String,
    /// JSON Schema of the answer.
    pub requested_schema: Value,
}

/// Result of `elicitation/create`.
#[derive(Debug, Clone, Deserialize)]
pub struct ElicitationResult {
    /// `accept`, `decline` or `cancel`.
    pub action: String,
    /// The form's values on `accept`.
    #[serde(default)]
    pub content: Value,
}

/// Option id: allow this one call.
pub const OPTION_ALLOW: &str = "allow";
/// Option id: refuse this one call.
pub const OPTION_REJECT: &str = "reject";
/// Option id: allow the call and install the session rule the server offers.
pub const OPTION_ALLOW_SESSION: &str = "allow_session";
/// Option id: leave a question unanswered.
pub const OPTION_SKIP: &str = "skip";
/// Prefix of the option id of a question's choice (`choice-0`, ...).
pub const OPTION_CHOICE: &str = "choice-";
