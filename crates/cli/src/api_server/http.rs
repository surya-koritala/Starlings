//! The HTTP/1.1 the API server speaks: one request per connection, JSON
//! bodies in and out, and server-sent events for streams.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MAX_HEAD: usize = 64 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// One parsed request.
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    /// A header by lower-case name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// The bearer token of `Authorization`, or `x-api-key`.
    pub fn token(&self) -> Option<&str> {
        self.header("authorization")
            .and_then(|value| {
                value
                    .strip_prefix("Bearer ")
                    .or_else(|| value.strip_prefix("bearer "))
            })
            .or_else(|| self.header("x-api-key"))
            .map(str::trim)
    }

    /// The body as JSON; an empty body is `{}`.
    pub fn json(&self) -> Result<Value, ApiError> {
        if self.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(json!({}));
        }
        serde_json::from_slice(&self.body)
            .map_err(|error| ApiError::invalid(format!("the body is not JSON: {error}")))
    }
}

/// Why a request could not be read.
pub enum ReadError {
    /// The connection closed or timed out.
    Closed,
    /// The request is malformed.
    Malformed,
    /// The body is larger than the configured limit.
    TooLarge,
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' if at + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[at + 1..at + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        at += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

async fn read_some(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Result<(), ReadError> {
    let mut chunk = [0u8; 16 * 1024];
    let read = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut chunk))
        .await
        .map_err(|_| ReadError::Closed)?
        .map_err(|_| ReadError::Closed)?;
    if read == 0 {
        return Err(ReadError::Closed);
    }
    buffer.extend_from_slice(&chunk[..read]);
    Ok(())
}

/// Read a `Transfer-Encoding: chunked` body whose first bytes are in `rest`.
async fn read_chunked(
    stream: &mut TcpStream,
    mut rest: Vec<u8>,
    max_body: usize,
) -> Result<Vec<u8>, ReadError> {
    let mut body = Vec::new();
    loop {
        let line_end = loop {
            if let Some(at) = rest.windows(2).position(|window| window == b"\r\n") {
                break at;
            }
            read_some(stream, &mut rest).await?;
        };
        let size_text = String::from_utf8_lossy(&rest[..line_end]).into_owned();
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| ReadError::Malformed)?;
        rest.drain(..line_end + 2);
        if size == 0 {
            return Ok(body);
        }
        if body.len() + size > max_body {
            return Err(ReadError::TooLarge);
        }
        while rest.len() < size + 2 {
            read_some(stream, &mut rest).await?;
        }
        body.extend_from_slice(&rest[..size]);
        rest.drain(..size + 2);
    }
}

/// Read one request. `max_body` of 0 means no limit.
pub async fn read_request(stream: &mut TcpStream, max_body: usize) -> Result<Request, ReadError> {
    let max_body = if max_body == 0 { usize::MAX } else { max_body };
    let mut buffer = Vec::with_capacity(4096);
    let head_end = loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
        if buffer.len() > MAX_HEAD {
            return Err(ReadError::Malformed);
        }
        read_some(stream, &mut buffer).await?;
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default().to_ascii_uppercase();
    let target = first.next().unwrap_or_default().to_string();
    if method.is_empty() || !target.starts_with('/') {
        return Err(ReadError::Malformed);
    }
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    if header("expect").is_some_and(|value| value.eq_ignore_ascii_case("100-continue")) {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await;
    }
    let rest = buffer[head_end + 4..].to_vec();
    let body = if header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked(stream, rest, max_body).await?
    } else {
        let length = match header("content-length") {
            Some(value) => value.parse::<usize>().map_err(|_| ReadError::Malformed)?,
            None => 0,
        };
        if length > max_body {
            return Err(ReadError::TooLarge);
        }
        let mut body = rest;
        while body.len() < length {
            read_some(stream, &mut body).await?;
        }
        body.truncate(length);
        body
    };
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let path = path.split('#').next().unwrap_or("/");
    let path = match path.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    };
    Ok(Request {
        method,
        path: percent_decode(&path.replace('+', "%2B")),
        query: parse_query(query),
        headers,
        body,
    })
}

/// An error answered in the OpenAI error shape.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub kind: &'static str,
    pub code: Option<&'static str>,
    pub message: String,
}

impl ApiError {
    pub fn new(status: u16, kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            code: None,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(400, "invalid_request_error", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, "not_found_error", message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(409, "conflict_error", message)
    }

    pub fn server(message: impl Into<String>) -> Self {
        Self::new(500, "server_error", message)
    }

    pub fn unauthorized() -> Self {
        Self {
            status: 401,
            kind: "invalid_request_error",
            code: Some("invalid_api_key"),
            message: "a valid API key is required: send `Authorization: Bearer KEY`".into(),
        }
    }

    /// The error body.
    pub fn body(&self) -> Value {
        json!({"error": {
            "message": self.message,
            "type": self.kind,
            "param": null,
            "code": self.code,
        }})
    }
}

impl From<kernel::conversation::ConversationError> for ApiError {
    fn from(error: kernel::conversation::ConversationError) -> Self {
        use kernel::syscall_server::WireErrorCode as Code;
        let status = match error.code {
            Code::InvalidRequest | Code::InvalidArgument => 400,
            Code::NotFound => 404,
            Code::Conflict => 409,
            Code::PermissionDenied | Code::AuthorizationDenied => 403,
            Code::QuotaExceeded => 429,
            Code::Provider => 502,
            Code::Unavailable => 503,
            _ => 500,
        };
        let kind = match status {
            400 => "invalid_request_error",
            404 => "not_found_error",
            409 => "conflict_error",
            403 => "permission_error",
            429 => "rate_limit_error",
            _ => "server_error",
        };
        Self::new(status, kind, error.message)
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

/// A complete response.
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.to_string().into_bytes(),
        }
    }

    pub fn ok(body: Value) -> Self {
        Self::json(200, &body)
    }

    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

impl From<ApiError> for Response {
    fn from(error: ApiError) -> Self {
        Self::json(error.status, &error.body())
    }
}

fn head(status: u16, headers: &[(String, String)], extra: &[(String, String)]) -> String {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason(status));
    for (name, value) in headers.iter().chain(extra) {
        // A header value never carries a line break.
        let value: String = value.chars().filter(|c| !c.is_control()).collect();
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(
        "X-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n",
    );
    head
}

/// Write `response` and close.
pub async fn write_response(
    stream: &mut TcpStream,
    response: Response,
    extra: &[(String, String)],
) -> std::io::Result<()> {
    let mut head = head(response.status, &response.headers, extra);
    head.push_str(&format!("Content-Length: {}\r\n\r\n", response.body.len()));
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&response.body).await?;
    stream.flush().await
}

/// A server-sent event stream. The response ends when the connection
/// closes.
pub struct Sse {
    stream: TcpStream,
    open: bool,
}

impl Sse {
    /// Send the response head.
    pub async fn start(mut stream: TcpStream, extra: &[(String, String)]) -> Self {
        let headers = vec![(
            "Content-Type".to_string(),
            "text/event-stream; charset=utf-8".to_string(),
        )];
        let mut head = head(200, &headers, extra);
        head.push_str("X-Accel-Buffering: no\r\n\r\n");
        let open = stream.write_all(head.as_bytes()).await.is_ok() && stream.flush().await.is_ok();
        Self { stream, open }
    }

    /// Whether the client is still there.
    pub fn is_open(&self) -> bool {
        self.open
    }

    async fn write(&mut self, text: String) {
        if self.open {
            self.open = self.stream.write_all(text.as_bytes()).await.is_ok()
                && self.stream.flush().await.is_ok();
        }
    }

    /// `data: <json>`.
    pub async fn data(&mut self, value: &Value) {
        self.write(format!("data: {value}\n\n")).await;
    }

    /// `event: <name>` with `data: <json>`.
    pub async fn event(&mut self, name: &str, value: &Value) {
        self.write(format!("event: {name}\ndata: {value}\n\n"))
            .await;
    }

    /// A comment line, which every client ignores.
    pub async fn comment(&mut self, text: &str) {
        let text = text.replace(['\r', '\n'], " ");
        self.write(format!(": {text}\n\n")).await;
    }

    /// The `[DONE]` line that ends an OpenAI stream.
    pub async fn done(&mut self) {
        self.write("data: [DONE]\n\n".to_string()).await;
    }

    /// Close the connection.
    pub async fn finish(mut self) {
        let _ = self.stream.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_and_escapes_decode() {
        let query = parse_query("limit=5&q=a%20b+c&flag");
        assert_eq!(query["limit"], "5");
        assert_eq!(query["q"], "a b c");
        assert_eq!(query["flag"], "");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn errors_have_the_openai_shape() {
        let body = ApiError::unauthorized().body();
        assert_eq!(body["error"]["code"], "invalid_api_key");
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert!(body["error"]["message"].is_string());
    }

    #[test]
    fn header_values_cannot_split_the_head() {
        let text = head(200, &[("X-A".into(), "a\r\nX-B: b".into())], &[]);
        assert!(!text.contains("\r\nX-B"));
    }
}
