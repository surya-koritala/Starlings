//! JSON-RPC 2.0 channels to one MCP server, and the client half of the
//! protocol (`initialize`, `ping`, `tools/*`, `resources/*`, `prompts/*`).
//!
//! Two transports carry the same messages: newline-delimited JSON over a
//! byte stream (the stdio transport, whose stream is the standard input and
//! output of a sandboxed server), and Streamable HTTP (one POST per message,
//! answered with JSON or a server-sent event stream).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;

/// Protocol revision this client asks for. Older servers answer with their
/// own revision, which is accepted.
pub(crate) const PROTOCOL_VERSION: &str = "2025-06-18";
/// Largest single message accepted from a server.
pub(crate) const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_LIST_PAGES: usize = 32;
const MAX_TOOLS_PER_SERVER: usize = 512;
/// Most resources or prompts one listing returns.
const MAX_LISTED: usize = 512;
/// How long an HTTP server may take to accept a notification.
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(20);
/// Lines of a server's standard error (and stray standard output) kept to
/// explain a failure.
const DIAGNOSTIC_LINES: usize = 12;

/// Why an exchange with a server failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum McpError {
    /// The connection is gone (the process exited, the pipe closed, the HTTP
    /// session expired). The server may be restarted.
    Transport(String),
    /// The server did not answer in time.
    Timeout,
    /// The server answered with something that is not valid MCP.
    Protocol(String),
    /// The server returned a JSON-RPC error.
    Remote { code: i64, message: String },
    /// The server refused the credentials (HTTP 401 or 403), and no newer
    /// token could be had.
    Auth(String),
}

impl std::fmt::Display for McpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(reason) => write!(formatter, "MCP connection lost: {reason}"),
            Self::Timeout => formatter.write_str("MCP server did not answer in time"),
            Self::Protocol(reason) => write!(formatter, "invalid MCP message: {reason}"),
            Self::Remote { code, message } => {
                write!(formatter, "MCP server error {code}: {message}")
            }
            Self::Auth(reason) => write!(formatter, "MCP authorization failed: {reason}"),
        }
    }
}

/// One live connection to an MCP server.
#[async_trait::async_trait]
pub(crate) trait Channel: Send + Sync {
    /// Send a request and wait for its result.
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, McpError>;
    /// Send a notification (no answer expected).
    async fn notify(&self, method: &str, params: Value) -> Result<(), McpError>;
    /// Whether the connection can still carry messages.
    fn alive(&self) -> bool;
    /// Whether the server announced `notifications/tools/list_changed` since
    /// the last call; reading clears the flag.
    fn take_tools_changed(&self) -> bool;
    /// Install what answers the server's own requests (sampling,
    /// elicitation) and receives its notifications. Set before `initialize`.
    fn set_inbound(&self, _inbound: Arc<dyn Inbound>) {}
    /// Close the connection and stop the server process, if any.
    async fn close(&self);
    /// The last lines the server wrote to standard error (or stray lines on
    /// standard output), to explain a failure.
    fn diagnostics(&self) -> Option<String> {
        None
    }
    /// Give a server that has stopped a moment to finish writing its last
    /// standard error lines, so [`Channel::diagnostics`] has them.
    async fn settle(&self) {}
}

/// Recent diagnostic lines of one server.
#[derive(Clone, Default)]
pub(crate) struct Diagnostics(Arc<Mutex<std::collections::VecDeque<String>>>);

impl Diagnostics {
    fn push(&self, line: &str) {
        if let Ok(mut lines) = self.0.lock() {
            if lines.len() == DIAGNOSTIC_LINES {
                lines.pop_front();
            }
            lines.push_back(super::printable(line).chars().take(300).collect());
        }
    }

    fn text(&self) -> Option<String> {
        let lines = self.0.lock().ok()?;
        (!lines.is_empty()).then(|| lines.iter().cloned().collect::<Vec<_>>().join("\n"))
    }
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, McpError>>>>>;

/// The client side of a session: what answers a server's requests
/// (`sampling/createMessage`, `elicitation/create`) and receives its
/// notifications.
#[async_trait::async_trait]
pub(crate) trait Inbound: Send + Sync {
    /// Answer `method`; the error is a JSON-RPC code and message.
    async fn request(&self, method: &str, params: Value) -> Result<Value, (i64, String)>;
    /// A notification arrived.
    fn notification(&self, method: &str, params: &Value);
}

/// Where a channel keeps its [`Inbound`] and its change flags.
#[derive(Clone, Default)]
pub(crate) struct ClientSide {
    inbound: Arc<std::sync::OnceLock<Arc<dyn Inbound>>>,
    tools_changed: Arc<AtomicBool>,
}

impl ClientSide {
    pub(crate) fn set(&self, inbound: Arc<dyn Inbound>) {
        let _ = self.inbound.set(inbound);
    }

    pub(crate) fn take_tools_changed(&self) -> bool {
        self.tools_changed.swap(false, Ordering::AcqRel)
    }

    /// Record a notification and pass it on.
    pub(crate) fn notified(&self, message: &Value, method: &str) {
        if method == "notifications/tools/list_changed" {
            self.tools_changed.store(true, Ordering::Release);
        }
        if let Some(inbound) = self.inbound.get() {
            inbound.notification(method, message.get("params").unwrap_or(&Value::Null));
        }
    }

    /// The answer to a request from the server: `ping` always, the rest
    /// through the installed [`Inbound`], refused without one.
    pub(crate) async fn answer(&self, id: Value, method: &str, message: &Value) -> Value {
        let outcome = match (method, self.inbound.get()) {
            ("ping", _) => Ok(json!({})),
            (_, Some(inbound)) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                inbound.request(method, params).await
            }
            (_, None) => Err((-32601, "method not supported by this client".to_string())),
        };
        match outcome {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": code, "message": message}
            }),
        }
    }
}

/// What a message from the server is, after classification.
pub(crate) enum Incoming {
    Response(u64, Result<Value, McpError>),
    Request(Value, String),
    Notification(String),
    Ignored,
}

pub(crate) fn classify(message: &Value) -> Incoming {
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id");
    match (method, id) {
        (Some(method), Some(id)) if !id.is_null() => Incoming::Request(id.clone(), method.into()),
        (Some(method), _) => Incoming::Notification(method.into()),
        (None, Some(id)) => {
            let Some(id) = id.as_u64() else {
                return Incoming::Ignored;
            };
            let outcome = match (message.get("result"), message.get("error")) {
                (_, Some(error)) => Err(McpError::Remote {
                    code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: super::printable(
                        error.get("message").and_then(Value::as_str).unwrap_or(""),
                    )
                    .chars()
                    .take(2048)
                    .collect(),
                }),
                (Some(result), None) => Ok(result.clone()),
                (None, None) => Err(McpError::Protocol("response has no result".into())),
            };
            Incoming::Response(id, outcome)
        }
        (None, None) => Incoming::Ignored,
    }
}

/// Read one newline-terminated message of at most `cap` bytes. `Ok(None)` at
/// end of stream.
async fn read_message<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    cap: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let (chunk, done) = match available.iter().position(|byte| *byte == b'\n') {
            Some(end) => (&available[..end], end + 1),
            None => (available, available.len()),
        };
        let complete = done != available.len() || chunk.len() < available.len();
        line.extend_from_slice(chunk);
        reader.consume(done);
        if line.len() > cap {
            return Err(std::io::Error::other("message exceeds the size limit"));
        }
        if complete {
            return Ok(Some(line));
        }
    }
}

/// A JSON-RPC channel over a byte stream: newline-delimited messages, as
/// the MCP stdio transport defines them.
pub(crate) struct StreamChannel {
    writer: Arc<tokio::sync::Mutex<Box<dyn AsyncWrite + Send + Unpin>>>,
    pending: Pending,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    side: ClientSide,
    reader: tokio::task::JoinHandle<()>,
    stderr: Option<tokio::task::JoinHandle<()>>,
    diagnostics: Diagnostics,
    /// The server process and anything that must live as long as it (the
    /// egress proxy and its socket directory).
    process: Mutex<Option<Box<dyn std::any::Any + Send>>>,
}

impl StreamChannel {
    /// Start reading `reader` and writing `writer`, and keep the last lines
    /// of `stderr`. `process` is dropped (which stops a sandboxed server)
    /// when the channel closes.
    pub(crate) fn new(
        reader: impl AsyncRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
        stderr: Option<Box<dyn AsyncRead + Send + Unpin>>,
        process: Option<Box<dyn std::any::Any + Send>>,
    ) -> Self {
        let diagnostics = Diagnostics::default();
        let stderr = stderr.map(|stderr| {
            let diagnostics = diagnostics.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                let mut logged = 0_usize;
                while let Ok(Some(line)) = lines.next_line().await {
                    if logged < 200 {
                        tracing::debug!(
                            "MCP server stderr: {}",
                            line.chars().take(500).collect::<String>()
                        );
                        logged += 1;
                    }
                    diagnostics.push(&line);
                }
            })
        });
        let writer: Arc<tokio::sync::Mutex<Box<dyn AsyncWrite + Send + Unpin>>> =
            Arc::new(tokio::sync::Mutex::new(Box::new(writer)));
        let pending: Pending = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let side = ClientSide::default();
        let task = {
            let (writer, pending, alive, side, diagnostics) = (
                writer.clone(),
                pending.clone(),
                alive.clone(),
                side.clone(),
                diagnostics.clone(),
            );
            tokio::spawn(async move {
                let mut reader = BufReader::new(reader);
                let reason = loop {
                    let line = match read_message(&mut reader, MAX_MESSAGE_BYTES).await {
                        Ok(Some(line)) => line,
                        Ok(None) => break "the server closed its output".to_string(),
                        Err(error) => break error.to_string(),
                    };
                    if line.iter().all(u8::is_ascii_whitespace) {
                        continue;
                    }
                    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                        // A server that logs to standard output breaks the
                        // protocol only for that line; keep it for the error.
                        diagnostics.push(&format!(
                            "(standard output, not JSON) {}",
                            String::from_utf8_lossy(&line)
                        ));
                        continue;
                    };
                    let messages = match value {
                        Value::Array(batch) => batch,
                        single => vec![single],
                    };
                    for message in messages {
                        match classify(&message) {
                            Incoming::Response(id, outcome) => {
                                let waiter = pending.lock().ok().and_then(|mut p| p.remove(&id));
                                if let Some(waiter) = waiter {
                                    let _ = waiter.send(outcome);
                                }
                            }
                            Incoming::Request(id, method) => {
                                // Answered off the reading task: a question
                                // to the user can take a while, and the
                                // server may keep talking meanwhile.
                                let (writer, side) = (writer.clone(), side.clone());
                                tokio::spawn(async move {
                                    let mut answer =
                                        side.answer(id, &method, &message).await.to_string();
                                    answer.push('\n');
                                    let mut writer = writer.lock().await;
                                    let _ = crate::wire_io::write_frame(
                                        &mut *writer,
                                        answer.as_bytes(),
                                    )
                                    .await;
                                });
                            }
                            Incoming::Notification(method) => side.notified(&message, &method),
                            Incoming::Ignored => {}
                        }
                    }
                };
                alive.store(false, Ordering::Release);
                let waiters: Vec<_> = pending
                    .lock()
                    .map(|mut pending| pending.drain().map(|(_, waiter)| waiter).collect())
                    .unwrap_or_default();
                for waiter in waiters {
                    let _ = waiter.send(Err(McpError::Transport(reason.clone())));
                }
            })
        };
        Self {
            writer,
            pending,
            next_id: AtomicU64::new(1),
            alive,
            side,
            reader: task,
            stderr,
            diagnostics,
            process: Mutex::new(process),
        }
    }

    async fn send(&self, message: &Value) -> Result<(), McpError> {
        if !self.alive() {
            return Err(McpError::Transport("the server is not running".into()));
        }
        let mut line = message.to_string();
        line.push('\n');
        let mut writer = self.writer.lock().await;
        let written = crate::wire_io::write_frame(&mut *writer, line.as_bytes()).await;
        written.map_err(|error| {
            self.alive.store(false, Ordering::Release);
            McpError::Transport(error.to_string())
        })
    }
}

#[async_trait::async_trait]
impl Channel for StreamChannel {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .map_err(|_| McpError::Transport("channel state poisoned".into()))?
            .insert(id, sender);
        let sent = self
            .send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        let outcome = match sent {
            Ok(()) => match tokio::time::timeout(timeout, receiver).await {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(_)) => Err(McpError::Transport("the server stopped".into())),
                Err(_) => Err(McpError::Timeout),
            },
            Err(error) => Err(error),
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&id);
        }
        outcome
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn take_tools_changed(&self) -> bool {
        self.side.take_tools_changed()
    }

    fn set_inbound(&self, inbound: Arc<dyn Inbound>) {
        self.side.set(inbound);
    }

    async fn close(&self) {
        self.alive.store(false, Ordering::Release);
        self.reader.abort();
        let _ = self.writer.lock().await.shutdown().await;
        let process = self
            .process
            .lock()
            .ok()
            .and_then(|mut process| process.take());
        drop(process);
    }

    fn diagnostics(&self) -> Option<String> {
        self.diagnostics.text()
    }

    async fn settle(&self) {
        if let Some(stderr) = &self.stderr {
            for _ in 0..50 {
                if stderr.is_finished() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

impl Drop for StreamChannel {
    fn drop(&mut self) {
        self.reader.abort();
        if let Some(stderr) = &self.stderr {
            stderr.abort();
        }
    }
}

/// Where an HTTP channel gets its bearer token: a fixed value, or OAuth
/// tokens that are refreshed when they expire or are refused.
#[async_trait::async_trait]
pub(crate) trait BearerSource: Send + Sync {
    /// The token to send now.
    async fn token(&self) -> Result<zeroize::Zeroizing<String>, String>;
    /// The server refused `rejected`: a newer token, if one can be had.
    async fn refresh(&self, rejected: &str) -> Result<Option<zeroize::Zeroizing<String>>, String>;
}

/// A token read once from configuration; it is never refreshed.
pub(crate) struct StaticBearer(pub zeroize::Zeroizing<String>);

#[async_trait::async_trait]
impl BearerSource for StaticBearer {
    async fn token(&self) -> Result<zeroize::Zeroizing<String>, String> {
        Ok(self.0.clone())
    }

    async fn refresh(&self, _: &str) -> Result<Option<zeroize::Zeroizing<String>>, String> {
        Ok(None)
    }
}

/// A Streamable HTTP channel: every message is one POST to the server's
/// endpoint; the answer is a JSON body or a server-sent event stream. After
/// `initialize` a standalone GET stream, where the server offers one,
/// carries its notifications and its own requests.
pub(crate) struct HttpChannel {
    inner: Arc<HttpInner>,
    /// Open the standalone stream after `initialize`.
    listen: bool,
    listener: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

struct HttpInner {
    client: reqwest::Client,
    url: reqwest::Url,
    auth: Option<Arc<dyn BearerSource>>,
    session: Mutex<Option<String>>,
    protocol: Mutex<Option<String>>,
    next_id: AtomicU64,
    alive: AtomicBool,
    side: ClientSide,
}

/// Why the server refused the credentials, from its 401 or 403 answer.
pub(crate) fn refusal(response: &reqwest::Response) -> String {
    let status = response.status();
    let detail = response
        .headers()
        .get(reqwest::header::WWW_AUTHENTICATE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            ["error_description=\"", "error=\""].iter().find_map(|key| {
                let start = value.find(key)? + key.len();
                let end = value[start..].find('"')? + start;
                Some(
                    super::printable(&value[start..end])
                        .chars()
                        .take(200)
                        .collect::<String>(),
                )
            })
        });
    let meaning = if status == reqwest::StatusCode::FORBIDDEN {
        "the credentials lack a permission (scope) this request needs"
    } else {
        "no valid credentials were sent"
    };
    match detail {
        Some(detail) => format!("HTTP {status}: {meaning} ({detail})"),
        None => format!("HTTP {status}: {meaning}"),
    }
}

/// Send what `build` makes with the current token. A 401 is answered once
/// with a refreshed token, when the credential source has one: the server
/// rejected the request before acting on it, so sending it again is safe.
pub(crate) async fn send_authorized(
    auth: Option<&Arc<dyn BearerSource>>,
    build: impl Fn(Option<&str>) -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, McpError> {
    let mut token = match auth {
        Some(auth) => Some(auth.token().await.map_err(McpError::Auth)?),
        None => None,
    };
    let mut refreshed = false;
    loop {
        let response = build(token.as_ref().map(|token| token.as_str()))
            .send()
            .await
            .map_err(|error| McpError::Transport(error.without_url().to_string()))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED && !refreshed {
            if let (Some(auth), Some(rejected)) = (auth, &token) {
                if let Some(newer) = auth.refresh(rejected).await.map_err(McpError::Auth)? {
                    token = Some(newer);
                    refreshed = true;
                    continue;
                }
            }
        }
        if matches!(
            status,
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(McpError::Auth(refusal(&response)));
        }
        return Ok(response);
    }
}

impl HttpInner {
    fn headers(
        &self,
        mut request: reqwest::RequestBuilder,
        token: Option<&str>,
    ) -> reqwest::RequestBuilder {
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(session) = self.session.lock().ok().and_then(|s| s.clone()) {
            request = request.header("Mcp-Session-Id", session);
        }
        if let Some(protocol) = self.protocol.lock().ok().and_then(|p| p.clone()) {
            request = request.header("MCP-Protocol-Version", protocol);
        }
        request
    }

    async fn send(&self, body: &Value) -> Result<reqwest::Response, McpError> {
        send_authorized(self.auth.as_ref(), |token| {
            self.headers(
                self.client
                    .post(self.url.clone())
                    .header(
                        reqwest::header::ACCEPT,
                        "application/json, text/event-stream",
                    )
                    .json(body),
                token,
            )
        })
        .await
    }

    fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Act on one message from the server. The answer to request `want`
    /// is returned; the server's own requests are answered with a POST of
    /// their own; notifications are recorded.
    async fn dispatch(&self, message: Value, want: Option<u64>) -> Option<Result<Value, McpError>> {
        match classify(&message) {
            Incoming::Response(id, outcome) if Some(id) == want => return Some(outcome),
            Incoming::Request(id, method) => {
                let answer = self.side.answer(id, &method, &message).await;
                if let Err(error) = self.send(&answer).await {
                    tracing::debug!("MCP answer to `{method}` was not delivered: {error}");
                }
            }
            Incoming::Notification(method) => self.side.notified(&message, &method),
            _ => {}
        }
        None
    }

    /// Read a server-sent event stream message by message, until the answer
    /// to `want` arrives or the stream ends.
    async fn read_stream(
        &self,
        mut response: reqwest::Response,
        want: Option<u64>,
    ) -> Result<Option<Result<Value, McpError>>, McpError> {
        let mut parser = super::sse::SseParser::default();
        loop {
            let chunk = response
                .chunk()
                .await
                .map_err(|error| McpError::Transport(error.without_url().to_string()))?;
            let events = match &chunk {
                Some(chunk) => parser.feed(chunk)?,
                None => parser.finish().into_iter().collect(),
            };
            for event in events {
                let Ok(message) = serde_json::from_str::<Value>(&event.data) else {
                    continue;
                };
                if let Some(answer) = self.dispatch(message, want).await {
                    return Ok(Some(answer));
                }
            }
            if chunk.is_none() {
                return Ok(None);
            }
        }
    }

    /// POST `body`; the answer to request `want`, if the server gave one.
    async fn exchange(
        &self,
        body: &Value,
        want: Option<u64>,
    ) -> Result<Option<Result<Value, McpError>>, McpError> {
        if !self.alive() {
            return Err(McpError::Transport("the HTTP session has ended".into()));
        }
        let response = self.send(body).await?;
        let status = response.status();
        let has_session = self.session.lock().is_ok_and(|s| s.is_some());
        if status == reqwest::StatusCode::NOT_FOUND && has_session {
            self.alive.store(false, Ordering::Release);
            return Err(McpError::Transport("the HTTP session expired".into()));
        }
        if !status.is_success() {
            return Err(McpError::Protocol(match status.as_u16() {
                404 => "HTTP 404 Not Found: there is no MCP endpoint at this URL".into(),
                405 => "HTTP 405 Method Not Allowed: the URL does not take MCP requests by POST (for a server that speaks only the older HTTP+SSE transport set transport = \"sse\")".into(),
                _ => format!("HTTP status {status}"),
            }));
        }
        if let Some(session) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .filter(|value| value.len() <= 256)
        {
            if let Ok(mut current) = self.session.lock() {
                *current = Some(session.to_string());
            }
        }
        let event_stream = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        if event_stream {
            return self.read_stream(response, want).await;
        }
        let body = body_bytes(response).await?;
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        let messages = match serde_json::from_slice::<Value>(&body).map_err(|_| {
            McpError::Protocol("the response body is not JSON: is this an MCP endpoint?".into())
        })? {
            Value::Array(batch) => batch,
            single => vec![single],
        };
        let mut answer = None;
        for message in messages {
            if let Some(found) = self.dispatch(message, want).await {
                answer = Some(found);
            }
        }
        Ok(answer)
    }

    /// The standalone stream: a GET the server holds open for its
    /// notifications and requests. A server without one answers 405.
    async fn listen(self: Arc<Self>) {
        let mut failures = 0_u32;
        while self.alive() && failures < 5 {
            let opened = send_authorized(self.auth.as_ref(), |token| {
                self.headers(
                    self.client
                        .get(self.url.clone())
                        .header(reqwest::header::ACCEPT, "text/event-stream"),
                    token,
                )
            })
            .await;
            match opened {
                Ok(response) if response.status().is_success() => {
                    failures = 0;
                    if self.read_stream(response, None).await.is_err() {
                        failures += 1;
                    }
                }
                // No standalone stream here (405), or the session is gone.
                Ok(_) | Err(McpError::Auth(_)) => return,
                Err(_) => failures += 1,
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}

/// The whole body of `response`, up to the message size limit.
pub(crate) async fn body_bytes(mut response: reqwest::Response) -> Result<Vec<u8>, McpError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| McpError::Transport(error.without_url().to_string()))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_MESSAGE_BYTES {
            return Err(McpError::Protocol("response exceeds the size limit".into()));
        }
    }
    Ok(body)
}

impl HttpChannel {
    /// A channel through `client`, which must already be pinned to the
    /// admitted addresses and refuse redirects and ambient proxies.
    /// `listen` opens the standalone stream after `initialize`.
    pub(crate) fn new(
        client: reqwest::Client,
        url: reqwest::Url,
        auth: Option<Arc<dyn BearerSource>>,
        listen: bool,
    ) -> Self {
        Self {
            inner: Arc::new(HttpInner {
                client,
                url,
                auth,
                session: Mutex::new(None),
                protocol: Mutex::new(None),
                next_id: AtomicU64::new(1),
                alive: AtomicBool::new(true),
                side: ClientSide::default(),
            }),
            listen,
            listener: Mutex::new(None),
        }
    }

    /// Messages in a `text/event-stream` body: each event's `data` lines.
    #[cfg(test)]
    fn events(body: &str) -> Vec<Value> {
        let mut parser = super::sse::SseParser::default();
        let mut events = parser.feed(body.as_bytes()).unwrap_or_default();
        events.extend(parser.finish());
        events
            .iter()
            .filter_map(|event| serde_json::from_str(&event.data).ok())
            .collect()
    }
}

#[async_trait::async_trait]
impl Channel for HttpChannel {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, McpError> {
        let inner = &self.inner;
        let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let result = tokio::time::timeout(timeout, inner.exchange(&body, Some(id)))
            .await
            .map_err(|_| McpError::Timeout)??
            .ok_or_else(|| McpError::Protocol("no response to the request".into()))?;
        if method == "initialize" {
            if let Some(version) = result
                .as_ref()
                .ok()
                .and_then(|value| value.get("protocolVersion"))
                .and_then(Value::as_str)
            {
                if let Ok(mut protocol) = inner.protocol.lock() {
                    *protocol = Some(version.chars().take(32).collect());
                }
            }
        }
        result
    }

    /// A notification is answered with `202 Accepted`; the body, if any,
    /// is not read, so a server that keeps a stream open cannot hold the
    /// caller.
    async fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        if !self.alive() {
            return Err(McpError::Transport("the HTTP session has ended".into()));
        }
        let body = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let response = tokio::time::timeout(NOTIFY_TIMEOUT, self.inner.send(&body))
            .await
            .map_err(|_| McpError::Timeout)??;
        if !response.status().is_success() {
            return Err(McpError::Protocol(format!(
                "HTTP status {} for {method}",
                response.status()
            )));
        }
        if method == "notifications/initialized" && self.listen {
            if let Ok(mut listener) = self.listener.lock() {
                if listener.is_none() {
                    *listener = Some(tokio::spawn(self.inner.clone().listen()));
                }
            }
        }
        Ok(())
    }

    fn alive(&self) -> bool {
        self.inner.alive()
    }

    fn take_tools_changed(&self) -> bool {
        self.inner.side.take_tools_changed()
    }

    fn set_inbound(&self, inbound: Arc<dyn Inbound>) {
        self.inner.side.set(inbound);
    }

    async fn close(&self) {
        let inner = &self.inner;
        if !inner.alive.swap(false, Ordering::AcqRel) {
            return;
        }
        if let Some(listener) = self.listener.lock().ok().and_then(|mut l| l.take()) {
            listener.abort();
        }
        let session = inner.session.lock().ok().and_then(|s| s.clone());
        if let Some(session) = session {
            let mut request = inner
                .client
                .delete(inner.url.clone())
                .header("Mcp-Session-Id", session);
            if let Some(auth) = &inner.auth {
                if let Ok(Ok(token)) =
                    tokio::time::timeout(Duration::from_secs(2), auth.token()).await
                {
                    request = request.bearer_auth(token.as_str());
                }
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), request.send()).await;
        }
    }
}

impl Drop for HttpChannel {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.lock().ok().and_then(|mut l| l.take()) {
            listener.abort();
        }
    }
}

/// What a server said about itself in `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ServerInfo {
    pub name: String,
    pub version: String,
    pub protocol_version: String,
    /// The server offers `resources/list` and `resources/read`.
    #[serde(default)]
    pub resources: bool,
    /// The server offers `prompts/list` and `prompts/get`.
    #[serde(default)]
    pub prompts: bool,
}

/// Open the session: `initialize`, then `notifications/initialized`.
pub(crate) async fn initialize(
    channel: &dyn Channel,
    timeout: Duration,
    capabilities: Value,
) -> Result<ServerInfo, McpError> {
    let result = channel
        .request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": capabilities,
                "clientInfo": {"name": "starlings", "version": env!("CARGO_PKG_VERSION")},
            }),
            timeout,
        )
        .await?;
    let protocol_version = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| McpError::Protocol("initialize result has no protocolVersion".into()))?;
    let text = |field: &str| {
        super::printable(
            result
                .pointer(&format!("/serverInfo/{field}"))
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .chars()
        .take(128)
        .collect::<String>()
    };
    let offers = |capability: &str| {
        result
            .pointer(&format!("/capabilities/{capability}"))
            .is_some_and(Value::is_object)
    };
    let info = ServerInfo {
        name: text("name"),
        version: text("version"),
        protocol_version: protocol_version.chars().take(32).collect(),
        resources: offers("resources"),
        prompts: offers("prompts"),
    };
    channel
        .notify("notifications/initialized", json!({}))
        .await?;
    Ok(info)
}

/// `ping`: the round trip of one empty request.
pub(crate) async fn ping(channel: &dyn Channel, timeout: Duration) -> Result<(), McpError> {
    channel.request("ping", json!({}), timeout).await.map(drop)
}

/// The `key` arrays of every page of a paginated list method, following
/// `nextCursor` up to [`MAX_LIST_PAGES`] pages and `cap` entries.
async fn list_pages(
    channel: &dyn Channel,
    method: &str,
    key: &str,
    cap: usize,
    timeout: Duration,
) -> Result<Vec<Value>, McpError> {
    let mut items = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_LIST_PAGES {
        let params = match &cursor {
            Some(cursor) => json!({"cursor": cursor}),
            None => json!({}),
        };
        let page = channel.request(method, params, timeout).await?;
        let listed = page
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(|| McpError::Protocol(format!("{method} result has no {key} array")))?;
        items.extend(listed.iter().cloned());
        if items.len() > cap {
            return Err(McpError::Protocol(format!(
                "{method}: the server lists more than {cap} entries"
            )));
        }
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        if cursor.is_none() {
            return Ok(items);
        }
    }
    Err(McpError::Protocol(format!(
        "{method} did not finish within {MAX_LIST_PAGES} pages"
    )))
}

/// One tool as a server described it. Every field is untrusted input.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DiscoveredTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// `annotations.readOnlyHint`, if the server set it.
    pub read_only_hint: Option<bool>,
}

/// Every tool the server offers, following `nextCursor` pages up to a bound.
pub(crate) async fn list_tools(
    channel: &dyn Channel,
    timeout: Duration,
) -> Result<Vec<DiscoveredTool>, McpError> {
    let listed = list_pages(
        channel,
        "tools/list",
        "tools",
        MAX_TOOLS_PER_SERVER,
        timeout,
    )
    .await?;
    Ok(listed
        .iter()
        .filter_map(|tool| {
            Some(DiscoveredTool {
                name: tool.get("name")?.as_str()?.to_string(),
                description: text_field(tool, "description", usize::MAX),
                input_schema: tool.get("inputSchema").cloned().unwrap_or(Value::Null),
                read_only_hint: tool
                    .pointer("/annotations/readOnlyHint")
                    .and_then(Value::as_bool),
            })
        })
        .collect())
}

/// A string field of an untrusted object, at most `limit` characters.
fn text_field(item: &Value, key: &str, limit: usize) -> String {
    item.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(limit)
        .collect()
}

/// The outcome of `tools/call`: the text the tool returned, whether the
/// server flagged it as an error, and any structured content.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CallOutcome {
    pub text: String,
    pub is_error: bool,
    pub structured: Option<Value>,
}

/// Call one tool by its server-side name. `token`, when given, is sent as
/// the call's progress token, so a request the server makes while serving
/// the call can name the call it belongs to.
pub(crate) async fn call_tool(
    channel: &dyn Channel,
    name: &str,
    arguments: Value,
    token: Option<&str>,
    timeout: Duration,
) -> Result<CallOutcome, McpError> {
    let mut params = json!({"name": name, "arguments": arguments});
    if let Some(token) = token {
        params["_meta"] = json!({"progressToken": token});
    }
    let result = channel.request("tools/call", params, timeout).await?;
    let mut parts = Vec::new();
    for item in result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    parts.push(text.to_string());
                }
            }
            Some("resource") => {
                if let Some(text) = item.pointer("/resource/text").and_then(Value::as_str) {
                    parts.push(text.to_string());
                }
            }
            Some(other) => parts.push(format!("[{other} content omitted]")),
            None => {}
        }
    }
    Ok(CallOutcome {
        text: parts.join("\n"),
        is_error: result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        structured: result.get("structuredContent").cloned(),
    })
}

/// Every resource and resource template the server lists, reduced to the
/// fields a caller needs. A server that offers no templates is not an error.
pub(crate) async fn list_resources(
    channel: &dyn Channel,
    timeout: Duration,
) -> Result<Value, McpError> {
    let describe = |item: &Value, uri_key: &str| {
        json!({
            uri_key: text_field(item, uri_key, 2048),
            "name": text_field(item, "name", 256),
            "description": text_field(item, "description", 1024),
            "mime_type": text_field(item, "mimeType", 128),
        })
    };
    let resources = list_pages(channel, "resources/list", "resources", MAX_LISTED, timeout).await?;
    let templates = list_pages(
        channel,
        "resources/templates/list",
        "resourceTemplates",
        MAX_LISTED,
        timeout,
    )
    .await
    .unwrap_or_default();
    Ok(json!({
        "resources": resources.iter().map(|item| describe(item, "uri")).collect::<Vec<_>>(),
        "templates": templates.iter().map(|item| describe(item, "uriTemplate")).collect::<Vec<_>>(),
    }))
}

/// The text of one resource: text contents are kept, binary contents are
/// replaced by a placeholder naming their type and size.
pub(crate) async fn read_resource(
    channel: &dyn Channel,
    uri: &str,
    timeout: Duration,
) -> Result<String, McpError> {
    let result = channel
        .request("resources/read", json!({"uri": uri}), timeout)
        .await?;
    let parts: Vec<String> = result
        .get("contents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| match item.get("text").and_then(Value::as_str) {
            Some(text) => text.to_string(),
            None => format!(
                "[binary content omitted: {}, {} base64 characters]",
                item.get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown type"),
                item.get("blob").and_then(Value::as_str).map_or(0, str::len)
            ),
        })
        .collect();
    Ok(parts.join("\n"))
}

/// Every prompt the server lists, with its arguments.
pub(crate) async fn list_prompts(
    channel: &dyn Channel,
    timeout: Duration,
) -> Result<Value, McpError> {
    let prompts = list_pages(channel, "prompts/list", "prompts", MAX_LISTED, timeout).await?;
    Ok(Value::Array(
        prompts
            .iter()
            .map(|prompt| {
                let arguments: Vec<Value> = prompt
                    .get("arguments")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(32)
                    .map(|argument| {
                        json!({
                            "name": text_field(argument, "name", 128),
                            "description": text_field(argument, "description", 512),
                            "required": argument.get("required").and_then(Value::as_bool).unwrap_or(false),
                        })
                    })
                    .collect();
                json!({
                    "name": text_field(prompt, "name", 128),
                    "description": text_field(prompt, "description", 1024),
                    "arguments": arguments,
                })
            })
            .collect(),
    ))
}

/// One prompt rendered with `arguments`: its description and messages as
/// `{role, text}` (non-text content is replaced by a placeholder).
pub(crate) async fn get_prompt(
    channel: &dyn Channel,
    name: &str,
    arguments: &serde_json::Map<String, Value>,
    timeout: Duration,
) -> Result<Value, McpError> {
    let result = channel
        .request(
            "prompts/get",
            json!({"name": name, "arguments": arguments}),
            timeout,
        )
        .await?;
    let messages: Vec<Value> = result
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|message| {
            let content = message.get("content").unwrap_or(&Value::Null);
            let text = match content.get("type").and_then(Value::as_str) {
                Some("text") => text_field(content, "text", usize::MAX),
                Some("resource") => content
                    .pointer("/resource/text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                Some(other) => format!("[{other} content omitted]"),
                None => String::new(),
            };
            json!({"role": text_field(message, "role", 32), "text": text})
        })
        .collect();
    Ok(json!({
        "description": text_field(&result, "description", 1024),
        "messages": messages,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scripted in-memory server: answers `initialize`, `tools/list` and
    /// `tools/call`, and announces a list change when asked.
    fn scripted_server() -> StreamChannel {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let (server_read, mut server_write) = tokio::io::split(server);
        tokio::spawn(async move {
            let mut lines = BufReader::new(server_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = message.get("id").cloned() else {
                    continue;
                };
                let method = message["method"].as_str().unwrap_or("");
                let mut out = Vec::new();
                let reply = match method {
                    "initialize" => json!({"protocolVersion": "2025-03-26",
                        "serverInfo": {"name": "scripted", "version": "1"}, "capabilities": {}}),
                    "tools/list" if message["params"].get("cursor").is_none() => json!({
                        "tools": [{"name": "a", "inputSchema": {"type": "object"}}],
                        "nextCursor": "p2"}),
                    "tools/list" => json!({"tools": [{"name": "b",
                        "annotations": {"readOnlyHint": true}}]}),
                    "tools/call" => {
                        out.push(json!({"jsonrpc": "2.0", "id": 99, "method": "ping"}));
                        out.push(json!({"jsonrpc": "2.0",
                            "method": "notifications/tools/list_changed"}));
                        json!({"content": [{"type": "text", "text": "echo"},
                            {"type": "image", "data": "AAAA"}], "isError": false})
                    }
                    _ => {
                        out.push(json!({"jsonrpc": "2.0", "id": id,
                            "error": {"code": -32601, "message": "nope"}}));
                        Value::Null
                    }
                };
                if !reply.is_null() {
                    out.push(json!({"jsonrpc": "2.0", "id": id, "result": reply}));
                }
                for message in out {
                    let mut line = message.to_string();
                    line.push('\n');
                    server_write.write_all(line.as_bytes()).await.unwrap();
                }
            }
        });
        let (client_read, client_write) = tokio::io::split(client);
        StreamChannel::new(client_read, client_write, None, None)
    }

    #[tokio::test]
    async fn stream_channel_speaks_the_client_protocol() {
        let channel = scripted_server();
        let timeout = Duration::from_secs(5);
        let info = initialize(&channel, timeout, json!({})).await.unwrap();
        assert_eq!(info.name, "scripted");
        assert_eq!(info.protocol_version, "2025-03-26");
        let tools = list_tools(&channel, timeout).await.unwrap();
        assert_eq!(
            tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(tools[1].read_only_hint, Some(true));
        assert!(!channel.take_tools_changed());
        let outcome = call_tool(&channel, "a", json!({}), None, timeout)
            .await
            .unwrap();
        assert_eq!(outcome.text, "echo\n[image content omitted]");
        assert!(!outcome.is_error);
        // The list-change notification arrived before the response.
        assert!(channel.take_tools_changed());
        assert!(!channel.take_tools_changed());
        let error = channel
            .request("unknown", json!({}), timeout)
            .await
            .unwrap_err();
        assert!(matches!(error, McpError::Remote { code: -32601, .. }));
        channel.close().await;
        assert!(!channel.alive());
        assert!(matches!(
            channel.request("tools/list", json!({}), timeout).await,
            Err(McpError::Transport(_))
        ));
    }

    #[tokio::test]
    async fn a_dead_server_fails_pending_requests_and_oversized_lines_end_the_session() {
        let (client, server) = tokio::io::duplex(1024);
        let (client_read, client_write) = tokio::io::split(client);
        let channel = StreamChannel::new(client_read, client_write, None, None);
        drop(server);
        let error = channel
            .request("tools/list", json!({}), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, McpError::Transport(_)), "{error:?}");
        assert!(!channel.alive());

        let mut reader = BufReader::new(std::io::Cursor::new(vec![b'x'; 64]));
        assert!(read_message(&mut reader, 16).await.is_err());
        let mut reader = BufReader::new(std::io::Cursor::new(b"{}\n{\"a\":1}".to_vec()));
        assert_eq!(read_message(&mut reader, 16).await.unwrap().unwrap(), b"{}");
        assert_eq!(
            read_message(&mut reader, 16).await.unwrap().unwrap(),
            b"{\"a\":1}"
        );
        assert!(read_message(&mut reader, 16).await.unwrap().is_none());
    }

    #[test]
    fn diagnostics_keep_no_control_characters() {
        let diagnostics = Diagnostics::default();
        diagnostics.push("fail\x1b[2J\x1b]0;title\x07");
        let text = diagnostics.text().unwrap();
        assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
        assert!(text.contains('\u{241b}'));
    }

    #[test]
    fn server_sent_events_carry_one_message_per_event() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"x\"}\n\n\
                    data: {\"jsonrpc\":\"2.0\",\ndata: \"id\":1,\"result\":{}}\n\n: comment\n";
        let messages = HttpChannel::events(body);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["id"], 1);
    }
}
