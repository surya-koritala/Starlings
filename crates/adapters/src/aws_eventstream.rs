//! Decoder for the AWS event-stream framing (`application/vnd.amazon.eventstream`)
//! that Amazon Bedrock streams replies in. Each message is a length-prefixed
//! frame with typed headers, a payload and two CRC-32 checksums; both are
//! verified.

use kernel::ConnectorError;

/// Largest frame accepted. Bedrock's are a few kilobytes.
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Prelude (two lengths and their checksum) plus the trailing checksum.
const OVERHEAD: usize = 16;

/// One decoded message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Message {
    /// String-valued headers (`:event-type`, `:message-type`, ...).
    pub headers: Vec<(String, String)>,
    pub payload: Vec<u8>,
}

impl Message {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn invalid(detail: &str) -> ConnectorError {
    ConnectorError::ProtocolError(format!("invalid event-stream frame: {detail}"))
}

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn headers(mut bytes: &[u8]) -> Result<Vec<(String, String)>, ConnectorError> {
    let mut found = Vec::new();
    while !bytes.is_empty() {
        let name_len = usize::from(bytes[0]);
        let rest = bytes.get(1..).unwrap_or_default();
        if rest.len() < name_len + 1 {
            return Err(invalid("truncated header"));
        }
        let name = String::from_utf8_lossy(&rest[..name_len]).into_owned();
        let kind = rest[name_len];
        let value = &rest[name_len + 1..];
        // Value sizes by type: booleans carry none; strings and byte
        // arrays carry a two-byte length.
        let (skip, text) = match kind {
            0 | 1 => (0, None),
            2 => (1, None),
            3 => (2, None),
            4 => (4, None),
            5 | 8 => (8, None),
            9 => (16, None),
            6 | 7 => {
                if value.len() < 2 {
                    return Err(invalid("truncated header value"));
                }
                let len = usize::from(u16::from_be_bytes([value[0], value[1]]));
                if value.len() < 2 + len {
                    return Err(invalid("truncated header value"));
                }
                let text =
                    (kind == 7).then(|| String::from_utf8_lossy(&value[2..2 + len]).into_owned());
                (2 + len, text)
            }
            _ => return Err(invalid("unknown header type")),
        };
        if value.len() < skip {
            return Err(invalid("truncated header value"));
        }
        if let Some(text) = text {
            found.push((name, text));
        }
        bytes = &value[skip..];
    }
    Ok(found)
}

/// Collects bytes as they arrive and yields whole messages.
#[derive(Default)]
pub(crate) struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// True when bytes of an unfinished frame are held.
    pub(crate) fn has_partial(&self) -> bool {
        !self.buffer.is_empty()
    }

    /// The next whole message, if the buffer holds one.
    pub(crate) fn next(&mut self) -> Result<Option<Message>, ConnectorError> {
        if self.buffer.len() < 12 {
            return Ok(None);
        }
        let total = be32(&self.buffer[0..4]) as usize;
        let header_len = be32(&self.buffer[4..8]) as usize;
        if !(OVERHEAD..=MAX_FRAME_BYTES).contains(&total) || header_len > total - OVERHEAD {
            return Err(invalid("bad length"));
        }
        if crc32(&self.buffer[0..8]) != be32(&self.buffer[8..12]) {
            return Err(invalid("prelude checksum mismatch"));
        }
        if self.buffer.len() < total {
            return Ok(None);
        }
        let frame: Vec<u8> = self.buffer.drain(..total).collect();
        if crc32(&frame[..total - 4]) != be32(&frame[total - 4..]) {
            return Err(invalid("message checksum mismatch"));
        }
        Ok(Some(Message {
            headers: headers(&frame[12..12 + header_len])?,
            payload: frame[12 + header_len..total - 4].to_vec(),
        }))
    }
}

/// The typed error of an exception message (`:message-type: exception`).
fn exception(provider: &str, message: &Message) -> ConnectorError {
    let kind = message.header(":exception-type").unwrap_or("exception");
    let detail = format!("{kind}: {}", String::from_utf8_lossy(&message.payload));
    let status = match kind {
        "throttlingException" => reqwest::StatusCode::TOO_MANY_REQUESTS,
        "validationException" => reqwest::StatusCode::BAD_REQUEST,
        "modelTimeoutException" => reqwest::StatusCode::REQUEST_TIMEOUT,
        _ => reqwest::StatusCode::SERVICE_UNAVAILABLE,
    };
    crate::http_status_error(provider, status, Some(&detail), None, None)
}

/// Send `request` and feed each event of the event-stream reply, turned
/// into JSON by `event_json`, to `state`: the same contract, cancellation
/// and deadline as the SSE reader.
pub(crate) async fn send_controlled<D: crate::streaming::NativeSseProtocol>(
    provider: &str,
    request: reqwest::RequestBuilder,
    mut state: D,
    options: kernel::connector::LlmRequestOptions,
    cancellation: &tokio_util::sync::CancellationToken,
    events: Option<kernel::connector::ProviderEventSink>,
    event_json: fn(&Message) -> Result<Option<serde_json::Value>, ConnectorError>,
) -> Result<kernel::connector::LlmResponse, ConnectorError> {
    use tokio_stream::StreamExt;
    let read = async {
        let response = request
            .send()
            .await
            .map_err(|error| crate::transport_error(provider, error))?;
        if !response.status().is_success() {
            return Err(crate::provider_http_error(provider, response).await);
        }
        let mut bytes = response.bytes_stream();
        let mut decoder = Decoder::default();
        while let Some(chunk) = bytes.next().await {
            let chunk = chunk
                .map_err(|_| ConnectorError::StreamError("event stream transport failed".into()))?;
            decoder.push(&chunk);
            while let Some(message) = decoder.next()? {
                if message.header(":message-type") == Some("exception") {
                    return Err(exception(provider, &message));
                }
                let Some(json) = event_json(&message)? else {
                    continue;
                };
                for text in state.event(json)? {
                    if !text.is_empty() {
                        if let Some(sink) = &events {
                            sink.emit(kernel::connector::ProviderStreamEvent::TextDelta(text))
                                .await;
                        }
                    }
                }
                if state.complete() {
                    return state.finish();
                }
            }
        }
        if decoder.has_partial() {
            return Err(ConnectorError::StreamError(
                "event stream ended inside a frame".into(),
            ));
        }
        state.finish()
    };
    crate::streaming::controlled_provider_future(provider, options, cancellation, read).await
}

/// Encode a message with string headers. Used by tests and mock servers.
#[cfg(test)]
pub(crate) fn encode(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
    let mut header_bytes = Vec::new();
    for (name, value) in headers {
        header_bytes.push(name.len() as u8);
        header_bytes.extend_from_slice(name.as_bytes());
        header_bytes.push(7);
        header_bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
        header_bytes.extend_from_slice(value.as_bytes());
    }
    let total = (OVERHEAD + header_bytes.len() + payload.len()) as u32;
    let mut frame = Vec::new();
    frame.extend_from_slice(&total.to_be_bytes());
    frame.extend_from_slice(&(header_bytes.len() as u32).to_be_bytes());
    let prelude_crc = crc32(&frame);
    frame.extend_from_slice(&prelude_crc.to_be_bytes());
    frame.extend_from_slice(&header_bytes);
    frame.extend_from_slice(payload);
    let message_crc = crc32(&frame);
    frame.extend_from_slice(&message_crc.to_be_bytes());
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn frames_split_across_reads_decode_and_corruption_is_refused() {
        let first = encode(
            &[(":event-type", "chunk"), (":message-type", "event")],
            br#"{"bytes":"e30="}"#,
        );
        let second = encode(&[(":message-type", "exception")], b"{}");
        let mut wire = first.clone();
        wire.extend_from_slice(&second);

        let mut decoder = Decoder::default();
        let mut messages = Vec::new();
        for byte in &wire {
            decoder.push(&[*byte]);
            while let Some(message) = decoder.next().unwrap() {
                messages.push(message);
            }
        }
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].header(":event-type"), Some("chunk"));
        assert_eq!(messages[0].payload, br#"{"bytes":"e30="}"#);
        assert_eq!(messages[1].header(":message-type"), Some("exception"));
        assert!(!decoder.has_partial());

        let mut corrupt = first;
        let last = corrupt.len() - 6;
        corrupt[last] ^= 0xFF;
        let mut decoder = Decoder::default();
        decoder.push(&corrupt);
        assert!(decoder.next().is_err());
    }
}
