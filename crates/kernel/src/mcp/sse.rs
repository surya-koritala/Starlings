//! Server-sent events, and the older HTTP+SSE transport built on them.
//!
//! In the HTTP+SSE transport (MCP revision 2024-11-05) the client opens one
//! long-lived GET stream. The server's first event, `endpoint`, names the
//! URL that takes the client's messages by POST; every answer, request and
//! notification of the server then arrives as a `message` event on the
//! stream. The transport is carried by a [`StreamChannel`]: stream events
//! become its input lines and its output lines become POSTs, so requests,
//! the server's own requests and notifications behave as on stdio.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::channel::{send_authorized, BearerSource, McpError, StreamChannel, MAX_MESSAGE_BYTES};

/// How long a server may take to send its `endpoint` event.
const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a server may take to accept one posted message.
const POST_TIMEOUT: Duration = Duration::from_secs(60);

/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    /// The `event:` field; `message` when the server sent none.
    pub event: String,
    /// The `data:` lines, joined with newlines.
    pub data: String,
}

/// An incremental `text/event-stream` parser.
#[derive(Default)]
pub(crate) struct SseParser {
    line: Vec<u8>,
    event: String,
    data: String,
    has_data: bool,
}

impl SseParser {
    /// Add `bytes`; the events they complete.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Result<Vec<SseEvent>, McpError> {
        let mut events = Vec::new();
        for byte in bytes {
            if *byte != b'\n' {
                self.line.push(*byte);
                if self.line.len() + self.data.len() > MAX_MESSAGE_BYTES {
                    return Err(McpError::Protocol("event exceeds the size limit".into()));
                }
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let line = String::from_utf8_lossy(&line);
            let line = line.strip_suffix('\r').unwrap_or(&line);
            if line.is_empty() {
                events.extend(self.take());
            } else if let Some(rest) = line.strip_prefix("data:") {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                self.has_data = true;
            } else if let Some(rest) = line.strip_prefix("event:") {
                self.event = rest.trim().to_string();
            }
        }
        Ok(events)
    }

    /// The event a stream that ended without a blank line still holds.
    pub(crate) fn finish(&mut self) -> Option<SseEvent> {
        if !self.line.is_empty() {
            let _ = self.feed(b"\n");
        }
        self.take()
    }

    fn take(&mut self) -> Option<SseEvent> {
        let event = std::mem::take(&mut self.event);
        let data = std::mem::take(&mut self.data);
        std::mem::take(&mut self.has_data).then(|| SseEvent {
            event: if event.is_empty() {
                "message".into()
            } else {
                event
            },
            data,
        })
    }
}

/// Stops the transport's two tasks when the channel closes.
struct Tasks(Vec<tokio::task::JoinHandle<()>>);

impl Drop for Tasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// Where the server takes messages: `reference` resolved against the stream
/// URL. It must stay on the stream's origin, which is the only one the
/// client is pinned to and the egress policy admitted.
fn endpoint(stream: &reqwest::Url, reference: &str) -> Result<reqwest::Url, String> {
    let url = stream
        .join(reference.trim())
        .map_err(|_| "the server's `endpoint` event is not a URL".to_string())?;
    if url.scheme() != stream.scheme()
        || url.host_str() != stream.host_str()
        || url.port_or_known_default() != stream.port_or_known_default()
    {
        return Err("the server's `endpoint` event names another origin".into());
    }
    Ok(url)
}

/// Open the HTTP+SSE transport at `url` through `client`, which must
/// already be pinned to the admitted addresses.
pub(crate) async fn connect(
    client: reqwest::Client,
    url: reqwest::Url,
    auth: Option<Arc<dyn BearerSource>>,
) -> Result<StreamChannel, String> {
    let mut response = send_authorized(auth.as_ref(), |token| {
        let request = client
            .get(url.clone())
            .header(reqwest::header::ACCEPT, "text/event-stream");
        match token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    })
    .await
    .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "HTTP status {}: the URL does not serve an event stream",
            response.status()
        ));
    }
    let mut parser = SseParser::default();
    let mut early = Vec::new();
    let post_url = tokio::time::timeout(ENDPOINT_TIMEOUT, async {
        loop {
            let chunk = response
                .chunk()
                .await
                .map_err(|error| error.without_url().to_string())?
                .ok_or("the event stream ended before its `endpoint` event")?;
            let mut found = None;
            for event in parser.feed(&chunk).map_err(|error| error.to_string())? {
                if found.is_none() && event.event == "endpoint" {
                    found = Some(endpoint(&url, &event.data)?);
                } else {
                    early.push(event);
                }
            }
            if let Some(found) = found {
                return Ok::<_, String>(found);
            }
        }
    })
    .await
    .map_err(|_| "the server sent no `endpoint` event in time".to_string())??;

    let (mut inbound_write, inbound_read) = tokio::io::duplex(MAX_MESSAGE_BYTES);
    let (outbound_write, outbound_read) = tokio::io::duplex(MAX_MESSAGE_BYTES);
    let (mut notes_write, notes_read) = tokio::io::duplex(4096);

    let reader = tokio::spawn(async move {
        let mut pending = early;
        loop {
            for event in pending.drain(..) {
                if event.event != "message" {
                    continue;
                }
                // One line per message, whatever the server's layout.
                let Ok(message) = serde_json::from_str::<Value>(&event.data) else {
                    continue;
                };
                let line = format!("{message}\n");
                if inbound_write.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
            match response.chunk().await {
                Ok(Some(chunk)) => match parser.feed(&chunk) {
                    Ok(events) => pending = events,
                    Err(_) => return,
                },
                _ => return,
            }
        }
    });
    let stream = reader.abort_handle();
    let writer = tokio::spawn(async move {
        let mut lines = BufReader::new(outbound_read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let sent = tokio::time::timeout(
                POST_TIMEOUT,
                send_authorized(auth.as_ref(), |token| {
                    let request = client
                        .post(post_url.clone())
                        .header(reqwest::header::CONTENT_TYPE, "application/json")
                        .body(line.clone());
                    match token {
                        Some(token) => request.bearer_auth(token),
                        None => request,
                    }
                }),
            )
            .await;
            let problem = match sent {
                Ok(Ok(response)) if response.status().is_success() => continue,
                Ok(Ok(response)) => format!("HTTP status {} for a message", response.status()),
                Ok(Err(error)) => error.to_string(),
                Err(_) => "the server did not accept a message in time".to_string(),
            };
            let _ = notes_write
                .write_all(format!("{problem}\n").as_bytes())
                .await;
            // Ends the stream, which ends the channel.
            stream.abort();
            return;
        }
        stream.abort();
    });
    Ok(StreamChannel::new(
        inbound_read,
        outbound_write,
        Some(Box::new(notes_read)),
        Some(Box::new(Tasks(vec![reader, writer]))),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_parsed_across_chunk_boundaries() {
        let mut parser = SseParser::default();
        assert!(parser
            .feed(b"event: endpoint\r\ndata: /mes")
            .unwrap()
            .is_empty());
        let events = parser
            .feed(b"sages?s=1\r\n\r\n: keep-alive\n\ndata: {\"a\":\ndata: 1}\n\ndata: tail")
            .unwrap();
        assert_eq!(
            events,
            vec![
                SseEvent {
                    event: "endpoint".into(),
                    data: "/messages?s=1".into()
                },
                SseEvent {
                    event: "message".into(),
                    data: "{\"a\":\n1}".into()
                },
            ]
        );
        assert_eq!(parser.finish().unwrap().data, "tail");
        assert!(parser.finish().is_none());
    }

    #[test]
    fn the_message_endpoint_stays_on_the_stream_origin() {
        let stream = reqwest::Url::parse("https://mcp.example/sse").unwrap();
        assert_eq!(
            endpoint(&stream, "/messages?session=1").unwrap().as_str(),
            "https://mcp.example/messages?session=1"
        );
        assert!(endpoint(&stream, "https://mcp.example/m").is_ok());
        assert!(endpoint(&stream, "https://other.example/m").is_err());
        assert!(endpoint(&stream, "http://mcp.example/m").is_err());
    }
}
