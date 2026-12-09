//! Device drivers: tools served by a driver family built into the kernel.
//!
//! The Linux analogue is a character device with a `file_operations` table:
//! a family ([`Family`]) declares its tools ([`DriverTool`]) and one entry
//! point that serves them. Every tool is a [`ResourceType::Driver`] binding
//! with a full security declaration, so the syscall gate decides each call
//! like any other tool. A driver never reaches outside on its own:
//!
//! - HTTP goes through [`DriverHttp`]; for an agent's call that is the
//!   sandbox-checked transport (allow-list, public addresses, pinned DNS).
//! - Files and commands of the agent go through [`DriverContext::call_tool`],
//!   which runs a built-in tool as the same agent through the gate.
//!
//! User-space callers (the chat client's voice mode, the messaging gateway)
//! use the same provider code with [`DirectHttp`].

use crate::resources::{ResourceProvider, ResourceType};
use crate::sandbox::{SandboxAction, SandboxManager};
use crate::tools::{ApprovalPolicy, SecurityAction, ToolBinding, ToolSecurity};
use crate::{AgentId, IsolationLevel, ResourceError, SandboxId};
use futures_core::future::BoxFuture;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

pub mod board;
pub mod code;
pub mod console;
pub mod media;
pub mod misc;
pub mod sound;
pub mod webx;

/// Prefix of every driver tool's bound provider target (`driver:<tool>`).
pub const DRIVER_TARGET_PREFIX: &str = "driver:";
/// Provider operations of [`ResourceType::Driver`], one per [`DriverClass`].
pub const DRIVER_OPERATIONS: [&str; 4] = ["read", "write", "net", "exec"];
/// Default time one driver call may take.
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// Default bound on one HTTP response body a driver reads (64 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// What a driver tool does, which fixes its security action and capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverClass {
    /// Reads kernel-owned state; no side effect.
    Read,
    /// Changes kernel-owned or workspace state.
    Write,
    /// Contacts a network service.
    Net,
    /// Runs code or a program.
    Exec,
}

impl DriverClass {
    /// The provider operation of this class.
    pub fn operation(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Net => "net",
            Self::Exec => "exec",
        }
    }

    /// The security action of this class.
    pub fn action(self) -> SecurityAction {
        match self {
            Self::Read => SecurityAction::Read,
            Self::Write => SecurityAction::Write,
            Self::Net => SecurityAction::Network,
            Self::Exec => SecurityAction::Execute,
        }
    }

    pub(crate) fn for_operation(operation: &str) -> Option<Self> {
        match operation {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "net" => Some(Self::Net),
            "exec" => Some(Self::Exec),
            _ => None,
        }
    }
}

/// One tool a driver family serves.
#[derive(Debug, Clone)]
pub struct DriverTool {
    /// Tool name as the model calls it.
    pub name: &'static str,
    /// What the tool does (class, action, capability).
    pub class: DriverClass,
    /// Description shown to the model.
    pub description: String,
    /// JSON schema of the arguments.
    pub schema: Value,
    /// Approval the gate requires. `None` unless the tool acts for the user
    /// later or outside the session.
    pub approval: ApprovalPolicy,
    /// Longest one call may run.
    pub timeout: Duration,
}

impl DriverTool {
    /// A tool with no approval and the default timeout.
    pub fn new(name: &'static str, class: DriverClass, description: &str, schema: Value) -> Self {
        Self {
            name,
            class,
            description: description.to_string(),
            schema,
            approval: ApprovalPolicy::None,
            timeout: DEFAULT_CALL_TIMEOUT,
        }
    }

    /// Require an approval for every call.
    pub fn with_approval(mut self, approval: ApprovalPolicy) -> Self {
        self.approval = approval;
        self
    }

    /// Set the longest one call may run.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The registry binding of this tool.
    pub fn binding(&self) -> ToolBinding {
        let target = format!("{DRIVER_TARGET_PREFIX}{}", self.name);
        let mut security =
            ToolSecurity::constant(self.class.action(), &target).with_approval(self.approval);
        // A tool that runs a program runs it in the agent's sandbox.
        if self.class == DriverClass::Exec {
            security = security.sandboxed();
        }
        ToolBinding {
            name: self.name.to_string(),
            description: self.description.clone(),
            parameters_schema: self.schema.clone(),
            resource_type: ResourceType::Driver,
            operation: self.class.operation().to_string(),
            security,
        }
    }
}

/// Serves the tools of one family.
pub type DriverCall =
    for<'a> fn(&'a str, Value, &'a DriverContext) -> BoxFuture<'a, Result<Value, String>>;

/// A driver family: its tools and the entry point that serves them.
pub struct Family {
    /// Family name, also the name of its toolset.
    pub name: &'static str,
    /// The tools the family declares. Must not depend on configuration: the
    /// security catalog is built from it.
    pub tools: fn() -> Vec<DriverTool>,
    /// Whether `tool` can succeed with these settings. A tool that cannot is
    /// not offered to models; calling it still fails with the reason.
    pub available: fn(&str, &DriverSettings) -> bool,
    /// Serve one call.
    pub call: DriverCall,
}

/// Every built-in family.
pub const FAMILIES: [&Family; 7] = [
    &board::FAMILY,
    &code::FAMILY,
    &console::FAMILY,
    &media::FAMILY,
    &misc::FAMILY,
    &sound::FAMILY,
    &webx::FAMILY,
];

/// Every driver tool, with its family.
pub fn catalog() -> Vec<(&'static Family, DriverTool)> {
    FAMILIES
        .iter()
        .flat_map(|family| {
            (family.tools)()
                .into_iter()
                .map(move |tool| (*family, tool))
        })
        .collect()
}

/// Names of the tools of one family.
pub fn family_tool_names(family: &str) -> Vec<&'static str> {
    FAMILIES
        .iter()
        .filter(|candidate| candidate.name == family)
        .flat_map(|family| (family.tools)())
        .map(|tool| tool.name)
        .collect()
}

/// Operator settings of every family (their `config.toml` tables).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriverSettings {
    /// `[voice]`.
    pub voice: sound::VoiceSettings,
    /// `[media]`: image and video generation, image and video analysis.
    pub media: media::MediaSettings,
    /// `[code_execution]`.
    pub code: code::CodeSettings,
    /// `[web_extract]` and the extra search tools.
    pub web: webx::WebExtSettings,
    /// `[task_board]`.
    pub board: board::BoardSettings,
    /// `[integrations]`.
    pub misc: misc::IntegrationSettings,
    /// `[desktop_ui]`.
    pub ui: console::UiSettings,
    /// Where drivers keep files they produce (`<data_dir>/media`).
    pub data_dir: PathBuf,
}

/// HTTP method of a [`HttpRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// PUT.
    Put,
    /// PATCH.
    Patch,
    /// DELETE.
    Delete,
}

/// One part of a multipart form.
#[derive(Debug, Clone)]
pub struct Part {
    /// Field name.
    pub name: String,
    /// File name, for a file part.
    pub file_name: Option<String>,
    /// Content type, for a file part.
    pub content_type: Option<String>,
    /// The bytes (UTF-8 text for a plain field).
    pub data: Vec<u8>,
}

impl Part {
    /// A plain text field.
    pub fn text(name: &str, value: &str) -> Self {
        Self {
            name: name.into(),
            file_name: None,
            content_type: None,
            data: value.as_bytes().to_vec(),
        }
    }

    /// A file field.
    pub fn file(name: &str, file_name: &str, content_type: &str, data: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            file_name: Some(file_name.into()),
            content_type: Some(content_type.into()),
            data,
        }
    }
}

/// Body of a [`HttpRequest`].
#[derive(Debug, Clone, Default)]
pub enum Body {
    /// No body.
    #[default]
    Empty,
    /// A JSON document.
    Json(Value),
    /// Raw bytes with a content type.
    Bytes {
        /// `Content-Type` header.
        content_type: String,
        /// The bytes.
        data: Vec<u8>,
    },
    /// A multipart form.
    Multipart(Vec<Part>),
}

/// One request a driver makes.
///
/// Header values may hold an operator API key, so `Debug` prints header
/// names only and `secrets` lists the values removed from every error.
#[derive(Clone)]
pub struct HttpRequest {
    /// Method.
    pub method: Method,
    /// Target URL; its host is what the sandbox must admit.
    pub url: String,
    /// Request headers.
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: Body,
    /// Values that must never appear in results or errors.
    pub secrets: Vec<String>,
    /// Timeout of the whole request. Default 60 seconds.
    pub timeout: Option<Duration>,
    /// Bound on the response body. Default [`DEFAULT_MAX_RESPONSE_BYTES`].
    pub max_bytes: Option<usize>,
}

impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl HttpRequest {
    /// A request with no headers and no body.
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: Vec::new(),
            body: Body::Empty,
            secrets: Vec::new(),
            timeout: None,
            max_bytes: None,
        }
    }

    /// A GET.
    pub fn get(url: impl Into<String>) -> Self {
        Self::new(Method::Get, url)
    }

    /// A POST with a JSON body.
    pub fn post_json(url: impl Into<String>, body: Value) -> Self {
        let mut request = Self::new(Method::Post, url);
        request.body = Body::Json(body);
        request
    }

    /// Add a header.
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    /// Add `Authorization: Bearer <key>` and treat the key as a secret.
    pub fn bearer(self, key: &str) -> Self {
        self.secret_header("Authorization", &format!("Bearer {key}"), key)
    }

    /// Add a header whose value carries `secret`.
    pub fn secret_header(mut self, name: &str, value: &str, secret: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self.secrets.push(secret.to_string());
        self
    }

    /// Set the body.
    pub fn body(mut self, body: Body) -> Self {
        self.body = body;
        self
    }

    /// Set the timeout.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Replace every secret in `text` with `[redacted]`.
    pub fn redact(&self, text: &str) -> String {
        let mut text = text.to_string();
        for secret in self.secrets.iter().filter(|secret| !secret.is_empty()) {
            text = text.replace(secret.as_str(), "[redacted]");
        }
        text
    }
}

/// One HTTP response.
#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Response headers, names in lower case.
    pub headers: Vec<(String, String)>,
    /// Body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Whether the status is 2xx.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// A header value by lower-case name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }

    /// The body as text (lossy).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The body as JSON.
    pub fn json(&self) -> Result<Value, String> {
        serde_json::from_slice(&self.body)
            .map_err(|_| format!("the service returned status {} without JSON", self.status))
    }

    /// The JSON body of a 2xx reply, or an error naming the status and the
    /// start of the body.
    pub fn success_json(&self) -> Result<Value, String> {
        self.success()?;
        self.json()
    }

    /// `Ok` for a 2xx reply, else an error naming the status and the start of
    /// the body.
    pub fn success(&self) -> Result<(), String> {
        if self.ok() {
            return Ok(());
        }
        let text = self.text();
        let excerpt: String = text.chars().take(300).collect();
        Err(format!(
            "the service returned status {}: {}",
            self.status,
            excerpt.trim()
        ))
    }
}

/// Sends a driver's HTTP requests. Redirects are never followed.
#[async_trait::async_trait]
pub trait DriverHttp: Send + Sync {
    /// Send `request`. Fails when policy does not admit the destination.
    /// Errors never contain the request's secrets.
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String>;

    /// Send `request` and hand the body of a 2xx reply to `sink` piece by
    /// piece as it arrives (the returned response then has an empty body).
    /// A reply that is not 2xx keeps its body. Transports that cannot
    /// stream hand over the whole body at once.
    async fn send_streaming(
        &self,
        request: HttpRequest,
        sink: BodySink<'_>,
    ) -> Result<HttpResponse, String> {
        let mut response = self.send(request).await?;
        if response.ok() {
            sink(&std::mem::take(&mut response.body));
        }
        Ok(response)
    }
}

/// Receives the body of a streamed response piece by piece.
pub type BodySink<'a> = &'a mut (dyn FnMut(&[u8]) + Send);

/// Transport for operator-level callers (voice mode, the gateway, tests):
/// no sandbox, loopback allowed, no ambient proxy.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirectHttp;

#[async_trait::async_trait]
impl DriverHttp for DirectHttp {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        let url = crate::web::validated_url(&request.url)?;
        transmit(&request, url, None, None).await
    }

    async fn send_streaming(
        &self,
        request: HttpRequest,
        sink: BodySink<'_>,
    ) -> Result<HttpResponse, String> {
        let url = crate::web::validated_url(&request.url)?;
        transmit(&request, url, None, Some(sink)).await
    }
}

/// Transport for an agent's call: the sandbox admits each destination, and
/// in a confined sandbox the connection is pinned to public addresses.
pub(crate) struct SandboxHttp {
    pub manager: Option<Arc<dyn SandboxManager>>,
    pub sandbox: Option<(SandboxId, IsolationLevel)>,
}

#[async_trait::async_trait]
impl DriverHttp for SandboxHttp {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        let (url, pinned) = self.admit(&request).await?;
        transmit(&request, url, pinned, None).await
    }

    async fn send_streaming(
        &self,
        request: HttpRequest,
        sink: BodySink<'_>,
    ) -> Result<HttpResponse, String> {
        let (url, pinned) = self.admit(&request).await?;
        transmit(&request, url, pinned, Some(sink)).await
    }
}

/// A destination the sandbox admitted, and the addresses it is pinned to.
type Admitted = (reqwest::Url, Option<(String, Vec<std::net::SocketAddr>)>);

impl SandboxHttp {
    async fn admit(&self, request: &HttpRequest) -> Result<Admitted, String> {
        let url = crate::web::validated_url(&request.url)?;
        let host = url.host_str().unwrap_or("").to_string();
        let mut pinned = None;
        if let (Some(manager), Some((sandbox, isolation))) = (&self.manager, &self.sandbox) {
            manager
                .intercept_action(*sandbox, &SandboxAction::NetworkAccess(request.url.clone()))
                .map_err(|_| {
                    format!("destination '{host}' is not admitted by the sandbox network policy")
                })?;
            if *isolation != IsolationLevel::Trusted {
                let port = url
                    .port_or_known_default()
                    .ok_or_else(|| "network port denied".to_string())?;
                let literal = host
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<std::net::IpAddr>()
                    .ok();
                let addresses: Vec<std::net::SocketAddr> = match literal {
                    Some(ip) => vec![std::net::SocketAddr::new(ip, port)],
                    None => tokio::net::lookup_host((host.as_str(), port))
                        .await
                        .map_err(|_| "network name resolution denied".to_string())?
                        .collect(),
                };
                if addresses.is_empty()
                    || addresses
                        .iter()
                        .any(|address| !crate::sandbox::is_public_ip(address.ip()))
                {
                    return Err("network name resolved to a denied address".into());
                }
                if literal.is_none() {
                    pinned = Some((host, addresses));
                }
            }
        }
        Ok((url, pinned))
    }
}

async fn transmit(
    request: &HttpRequest,
    url: reqwest::Url,
    pinned: Option<(String, Vec<std::net::SocketAddr>)>,
    mut sink: Option<BodySink<'_>>,
) -> Result<HttpResponse, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(request.timeout.unwrap_or(Duration::from_secs(60)));
    if let Some((host, addresses)) = &pinned {
        builder = builder.resolve_to_addrs(host, addresses);
    }
    let client = builder
        .build()
        .map_err(|_| "network client unavailable".to_string())?;
    let mut outgoing = match request.method {
        Method::Get => client.get(url),
        Method::Post => client.post(url),
        Method::Put => client.put(url),
        Method::Patch => client.patch(url),
        Method::Delete => client.delete(url),
    }
    .header("User-Agent", "Starlings/1.0");
    for (name, value) in &request.headers {
        outgoing = outgoing.header(name.as_str(), value.as_str());
    }
    outgoing = match &request.body {
        Body::Empty => outgoing,
        Body::Json(body) => outgoing.json(body),
        Body::Bytes { content_type, data } => outgoing
            .header("Content-Type", content_type.as_str())
            .body(data.clone()),
        Body::Multipart(parts) => {
            let mut form = reqwest::multipart::Form::new();
            for part in parts {
                let mut piece = reqwest::multipart::Part::bytes(part.data.clone());
                if let Some(file_name) = &part.file_name {
                    piece = piece.file_name(file_name.clone());
                }
                if let Some(content_type) = &part.content_type {
                    piece = piece
                        .mime_str(content_type)
                        .map_err(|_| "invalid multipart content type".to_string())?;
                }
                form = form.part(part.name.clone(), piece);
            }
            outgoing.multipart(form)
        }
    };
    // reqwest errors can include the URL but never header values; the kind is
    // reported and anything request-specific is redacted.
    let mut response = outgoing.send().await.map_err(|error| {
        if error.is_timeout() {
            "network request timed out".to_string()
        } else if error.is_connect() {
            "network connection failed".to_string()
        } else {
            "network request failed".to_string()
        }
    })?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_ascii_lowercase(), request.redact(value)))
        })
        .collect();
    let limit = request.max_bytes.unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
    let streaming = (200..300).contains(&status);
    let mut body = Vec::new();
    let mut received = 0usize;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "network response failed".to_string())?
    {
        received = received.saturating_add(chunk.len());
        if received > limit {
            return Err(format!("network response exceeded {limit} bytes"));
        }
        match sink.as_mut() {
            Some(sink) if streaming => sink(&chunk),
            _ => body.extend_from_slice(&chunk),
        }
    }
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

/// What one driver call may use.
pub struct DriverContext {
    /// The calling agent; `None` for an operator-level caller.
    pub agent: Option<AgentId>,
    /// HTTP transport for this call.
    pub http: Arc<dyn DriverHttp>,
    /// Operator settings.
    pub settings: Arc<DriverSettings>,
    kernel: Weak<crate::AgentKernelImpl>,
    sandbox: Option<(Arc<dyn SandboxManager>, SandboxId)>,
    ui: Vec<Arc<dyn console::ClientUi>>,
}

impl DriverContext {
    /// A context for an operator-level caller (no agent, no sandbox).
    pub fn operator(settings: Arc<DriverSettings>) -> Self {
        Self {
            agent: None,
            http: Arc::new(DirectHttp),
            settings,
            kernel: Weak::new(),
            sandbox: None,
            ui: Vec::new(),
        }
    }

    /// The same context calling as `agent` (tests).
    #[cfg(test)]
    pub(crate) fn with_agent(mut self, agent: AgentId) -> Self {
        self.agent = Some(agent);
        self
    }

    /// The same context with these client windows (tests).
    #[cfg(test)]
    pub(crate) fn with_client_ui(mut self, ui: Vec<Arc<dyn console::ClientUi>>) -> Self {
        self.ui = ui;
        self
    }

    /// The client window showing the calling agent's conversation.
    pub fn client_ui(&self) -> Option<Arc<dyn console::ClientUi>> {
        let agent = self.agent?;
        self.ui.iter().find(|ui| ui.attached(agent)).cloned()
    }

    /// The same context with another transport (tests).
    pub fn with_http(mut self, http: Arc<dyn DriverHttp>) -> Self {
        self.http = http;
        self
    }

    /// The kernel, when the call came through one.
    pub fn kernel(&self) -> Result<Arc<crate::AgentKernelImpl>, String> {
        self.kernel
            .upgrade()
            .ok_or_else(|| "this tool needs a running kernel".to_string())
    }

    /// The calling agent.
    pub fn agent(&self) -> Result<AgentId, String> {
        self.agent
            .ok_or_else(|| "this tool needs a calling agent".to_string())
    }

    /// Run another tool as the calling agent, through the syscall gate and
    /// the broker. This is how a driver touches the agent's files and runs
    /// its commands: the nested call is authorized exactly like a call the
    /// model made itself.
    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<Value, String> {
        use crate::resources::ResourceBroker as _;
        let kernel = self.kernel()?;
        let agent = self.agent()?;
        let (prepared, _slot) = kernel
            .tool_registry
            .authorize_and_acquire_call(&kernel.syscall_gate, agent, name, &arguments)
            .await
            .map_err(|error| format!("{name} denied: {error}"))?;
        let response = kernel
            .resource_broker
            .execute(prepared.request)
            .await
            .map_err(|error| format!("{name} failed: {error}"))?;
        if response.success {
            Ok(response.data)
        } else {
            Err(format!(
                "{name} failed: {}",
                response.error.unwrap_or_default()
            ))
        }
    }

    /// Launch a command in the calling agent's sandbox, with
    /// `run_command`'s parameters. Only for a driver tool whose own
    /// declaration (class `Exec`, the approval `run_command` needs) the gate
    /// has just admitted: the call it serves is that command.
    pub async fn launch(&self, parameters: &Value) -> Result<Value, String> {
        let (manager, sandbox) = self
            .sandbox
            .as_ref()
            .ok_or("this tool needs an agent sandbox")?;
        manager
            .execute_process(*sandbox, parameters)
            .await
            .map_err(|error| error.to_string())
    }

    /// Read a whole file of the agent's workspace (through `read_file_bytes`).
    /// An operator-level caller reads the host path directly.
    pub async fn read_file(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
        use base64::Engine as _;
        if self.agent.is_none() {
            let data = tokio::fs::read(path)
                .await
                .map_err(|error| format!("cannot read {path}: {error}"))?;
            if data.len() > max_bytes {
                return Err(format!("{path} is larger than {max_bytes} bytes"));
            }
            return Ok(data);
        }
        const CHUNK: usize = 1024 * 1024;
        let mut data = Vec::new();
        loop {
            let reply = self
                .call_tool(
                    "read_file_bytes",
                    json!({"path": path, "offset": data.len(), "max_bytes": CHUNK}),
                )
                .await?;
            let encoded = reply
                .get("data_base64")
                .or_else(|| reply.get("data"))
                .and_then(Value::as_str)
                .ok_or_else(|| "read_file_bytes returned no data".to_string())?;
            let chunk = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| "read_file_bytes returned invalid data".to_string())?;
            let read = chunk.len();
            data.extend_from_slice(&chunk);
            if data.len() > max_bytes {
                return Err(format!("{path} is larger than {max_bytes} bytes"));
            }
            let done = reply
                .get("eof")
                .and_then(Value::as_bool)
                .unwrap_or(read < CHUNK);
            if done || read == 0 {
                return Ok(data);
            }
        }
    }

    /// Write a file of the agent's workspace (through `write_file_bytes`).
    /// An operator-level caller writes the host path directly.
    pub async fn write_file(&self, path: &str, data: &[u8]) -> Result<(), String> {
        use base64::Engine as _;
        if self.agent.is_none() {
            if let Some(parent) = std::path::Path::new(path).parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            return tokio::fs::write(path, data)
                .await
                .map_err(|error| format!("cannot write {path}: {error}"));
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(data);
        self.call_tool(
            "write_file_bytes",
            json!({"path": path, "data_base64": encoded}),
        )
        .await
        .map(|_| ())
    }

    /// Save bytes a driver produced. With `output_path` the file is written
    /// in the agent's workspace; without one it goes to the kernel's media
    /// directory (`<data_dir>/media/<kind>/`). Returns the path.
    pub async fn save_output(
        &self,
        kind: &str,
        extension: &str,
        output_path: Option<&str>,
        data: &[u8],
    ) -> Result<String, String> {
        if let Some(path) = output_path.filter(|path| !path.trim().is_empty()) {
            self.write_file(path, data).await?;
            return Ok(path.to_string());
        }
        let directory = self.settings.data_dir.join("media").join(kind);
        tokio::fs::create_dir_all(&directory)
            .await
            .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
        let path = directory.join(format!("{}.{extension}", uuid::Uuid::new_v4().simple()));
        tokio::fs::write(&path, data)
            .await
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// One request to a model: the auxiliary model when one is configured,
    /// else the calling agent's own. Returns the reply text.
    pub async fn complete(
        &self,
        system: &str,
        user: &str,
        max_output_tokens: u32,
    ) -> Result<String, String> {
        let kernel = self.kernel()?;
        let agent = self.agent()?;
        let provider = match kernel.auxiliary_provider() {
            Some(provider) => provider,
            None => kernel
                .agent_manager
                .get_agent_provider(agent)
                .ok_or("the agent has no provider")?,
        };
        let messages = vec![
            crate::connector::StandardMessage::system(system),
            crate::connector::StandardMessage::user(user),
        ];
        let outcome = crate::context::consolidation::side_request(
            &kernel,
            agent,
            &provider,
            messages,
            max_output_tokens,
        )
        .await?;
        Ok(outcome.response.content)
    }
}

/// An API key from the environment variable an operator named, or from the
/// first set variable of `defaults`.
pub fn api_key(configured: Option<&str>, defaults: &[&str]) -> Result<String, String> {
    let names: Vec<&str> = match configured {
        Some(name) => vec![name],
        None => defaults.to_vec(),
    };
    names
        .iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .filter(|key| !key.trim().is_empty())
        })
        .ok_or_else(|| format!("no API key: set {}", names.join(" or ")))
}

/// Whether [`api_key`] would find a key.
pub fn has_api_key(configured: Option<&str>, defaults: &[&str]) -> bool {
    api_key(configured, defaults).is_ok()
}

/// A required string argument.
pub fn required_str<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("`{name}` is required"))
}

/// An optional string argument.
pub fn optional_str<'a>(arguments: &'a Value, name: &str) -> Option<&'a str> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
}

/// The kernel half of [`ResourceType::Driver`]: routes an admitted call to
/// its family.
pub struct DriverHost {
    settings: std::sync::RwLock<Arc<DriverSettings>>,
    kernel: std::sync::RwLock<Weak<crate::AgentKernelImpl>>,
    http_override: std::sync::RwLock<Option<Arc<dyn DriverHttp>>>,
    ui: std::sync::RwLock<Vec<Arc<dyn console::ClientUi>>>,
}

impl Default for DriverHost {
    fn default() -> Self {
        Self {
            settings: std::sync::RwLock::new(Arc::new(DriverSettings::default())),
            kernel: std::sync::RwLock::new(Weak::new()),
            http_override: std::sync::RwLock::new(None),
            ui: std::sync::RwLock::new(Vec::new()),
        }
    }
}

impl DriverHost {
    /// Install the operator's settings.
    pub fn configure(&self, settings: DriverSettings) {
        *self
            .settings
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(settings);
    }

    /// The current settings.
    pub fn settings(&self) -> Arc<DriverSettings> {
        self.settings
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Give drivers the kernel they run in ([`DriverContext::call_tool`]).
    pub fn attach(&self, kernel: &Arc<crate::AgentKernelImpl>) {
        *self
            .kernel
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::downgrade(kernel);
    }

    /// Replace the transport of every call (tests).
    pub fn set_http(&self, http: Option<Arc<dyn DriverHttp>>) {
        *self
            .http_override
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = http;
    }

    /// Register a client window ([`console::ClientUi`]).
    pub fn add_client_ui(&self, ui: Arc<dyn console::ClientUi>) {
        self.ui
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(ui);
    }

    fn client_uis(&self) -> Vec<Arc<dyn console::ClientUi>> {
        self.ui
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Whether `agent` can use `tool` now: a `desktop_ui` tool needs a client
    /// window showing the agent's conversation. Other tools answer `true`.
    pub fn reachable(&self, agent: AgentId, tool: &str) -> bool {
        !console::is_ui_tool(tool) || self.client_uis().iter().any(|ui| ui.attached(agent))
    }

    /// Whether `tool` is a driver tool that can succeed with the current
    /// settings. Tools of other providers answer `true`.
    pub fn available(&self, tool: &str) -> bool {
        let settings = self.settings();
        catalog()
            .iter()
            .find(|(_, candidate)| candidate.name == tool)
            .is_none_or(|(family, _)| (family.available)(tool, &settings))
    }

    /// Longest `tool` may run.
    pub fn timeout(&self, tool: &str) -> Duration {
        catalog()
            .iter()
            .find(|(_, candidate)| candidate.name == tool)
            .map_or(DEFAULT_CALL_TIMEOUT, |(_, tool)| tool.timeout)
    }

    /// The tool a request's bound target names.
    pub(crate) fn tool_of(parameters: &Value) -> Result<&str, ResourceError> {
        parameters
            .get(crate::resources::BOUND_TARGET_PARAMETER)
            .and_then(Value::as_str)
            .and_then(|target| target.strip_prefix(DRIVER_TARGET_PREFIX))
            .ok_or_else(|| ResourceError::OperationFailed("missing driver target".into()))
    }

    /// Serve one admitted call.
    pub(crate) async fn execute(
        &self,
        operation: &str,
        parameters: &Value,
        manager: Option<Arc<dyn SandboxManager>>,
        sandbox: Option<(SandboxId, IsolationLevel)>,
    ) -> Result<Value, ResourceError> {
        let name = Self::tool_of(parameters)?;
        let (family, tool) = catalog()
            .into_iter()
            .find(|(_, tool)| tool.name == name)
            .ok_or_else(|| ResourceError::OperationFailed(format!("no driver serves '{name}'")))?;
        if tool.class.operation() != operation {
            return Err(ResourceError::OperationFailed(
                "driver operation does not match the tool's declaration".into(),
            ));
        }
        let agent = parameters
            .get("agent")
            .and_then(Value::as_str)
            .and_then(|agent| uuid::Uuid::parse_str(agent).ok());
        let arguments = parameters
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let http = self
            .http_override
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| {
                Arc::new(SandboxHttp {
                    manager: manager.clone(),
                    sandbox: sandbox.clone(),
                })
            });
        let launcher = manager
            .zip(sandbox)
            .filter(|_| tool.class == DriverClass::Exec)
            .map(|(manager, (sandbox, _))| (manager, sandbox));
        let context = DriverContext {
            agent,
            http,
            settings: self.settings(),
            kernel: self
                .kernel
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            sandbox: launcher,
            ui: self.client_uis(),
        };
        match tokio::time::timeout(tool.timeout, (family.call)(name, arguments, &context)).await {
            Ok(result) => result.map_err(ResourceError::OperationFailed),
            Err(_) => Err(ResourceError::OperationFailed(format!(
                "{name} timed out after {} seconds",
                tool.timeout.as_secs()
            ))),
        }
    }
}

/// [`ResourceType::Driver`] provider. The broker serves driver calls itself
/// (it owns the sandbox identity the transport needs); this provider exists
/// so discovery lists the operations.
pub struct DriverResourceProvider;

#[async_trait::async_trait]
impl ResourceProvider for DriverResourceProvider {
    fn resource_type(&self) -> ResourceType {
        ResourceType::Driver
    }

    fn supported_operations(&self) -> Vec<String> {
        DRIVER_OPERATIONS
            .iter()
            .map(|op| (*op).to_string())
            .collect()
    }

    async fn execute(&self, _operation: &str, _params: &Value) -> Result<Value, ResourceError> {
        Err(ResourceError::OperationFailed(
            "driver calls are served by the resource broker".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_driver_tool_has_a_valid_declaration_and_a_unique_name() {
        let mut names = std::collections::HashSet::new();
        for (family, tool) in catalog() {
            assert!(names.insert(tool.name), "{} is declared twice", tool.name);
            let binding = tool.binding();
            assert_eq!(binding.resource_type, ResourceType::Driver);
            assert_eq!(
                DriverClass::for_operation(&binding.operation),
                Some(tool.class)
            );
            assert!(
                tool.schema.get("type").and_then(Value::as_str) == Some("object"),
                "{}::{} needs an object schema",
                family.name,
                tool.name
            );
        }
        let catalog = crate::tools::ToolRegistry::default_security_catalog();
        for name in names {
            assert!(catalog.contains_key(name), "{name} is not in the catalog");
            assert_ne!(
                crate::syscall_gate::classify_tool(name).action,
                "",
                "{name} is not classified"
            );
        }
    }

    #[test]
    fn redaction_removes_secrets() {
        let request = HttpRequest::get("https://api.example.com/v1").bearer("sk-secret");
        assert_eq!(request.redact("bad key sk-secret"), "bad key [redacted]");
        assert!(!format!("{request:?}").contains("sk-secret"));
    }
}
