//! MCP server events delivered to a webhook.
//!
//! A server's notifications (a changed tool, resource or prompt list, an
//! updated resource it was asked to watch, a log message) are posted as
//! JSON to the URL in `[mcp.events]`. With `secret_env` set, each delivery
//! carries `X-Starlings-Signature: sha256=<hex>`, the HMAC-SHA256 of the
//! body, so the receiver can tell it came from this kernel.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Largest event body delivered.
const MAX_EVENT_BYTES: usize = 256 * 1024;
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);

/// `[mcp.events]`: where MCP server notifications are delivered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpEventsConfig {
    /// The URL that takes each event by POST (`https`, or `http` to a
    /// loopback address). Unset: events are not delivered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    /// Environment variable holding the signing secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_env: Option<String>,
    /// Notification methods to deliver, without the `notifications/`
    /// prefix (`tools/list_changed`, `resources/updated`, `message`, ...).
    /// Empty: every notification except `progress` and `cancelled`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

impl McpEventsConfig {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if let Some(url) = &self.webhook_url {
            super::oauth::checked_url(url, "[mcp.events] webhook_url")?;
        }
        Ok(())
    }

    /// Whether `method` (a full notification method) is delivered.
    pub fn delivers(&self, method: &str) -> bool {
        let Some(event) = method.strip_prefix("notifications/") else {
            return false;
        };
        if self.webhook_url.is_none() {
            return false;
        }
        if self.events.is_empty() {
            !matches!(event, "progress" | "cancelled")
        } else {
            self.events.iter().any(|wanted| wanted == event)
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The delivery body of one event.
pub fn body(server: &str, method: &str, params: &Value) -> Value {
    json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "source": "mcp",
        "server": server,
        "event": method.strip_prefix("notifications/").unwrap_or(method),
        "at": chrono::Utc::now().to_rfc3339(),
        "data": params,
    })
}

/// The value of `X-Starlings-Signature` for `body` under `secret`.
pub fn signature(secret: &[u8], body: &[u8]) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    format!("sha256={}", hex(ring::hmac::sign(&key, body).as_ref()))
}

/// Deliver one notification of `server`, if the configuration wants it.
/// Delivery runs on its own task and never holds the server's connection.
pub(crate) fn deliver(config: &McpEventsConfig, server: &str, method: &str, params: &Value) {
    if !config.delivers(method) {
        return;
    }
    let Some(url) = config.webhook_url.clone() else {
        return;
    };
    let Ok(bytes) = serde_json::to_vec(&body(server, method, params)) else {
        return;
    };
    if bytes.len() > MAX_EVENT_BYTES {
        tracing::warn!(server, method, "MCP event not delivered: it is too large");
        return;
    }
    let secret = config
        .secret_env
        .as_deref()
        .and_then(|name| std::env::var(name).ok())
        .filter(|secret| !secret.is_empty());
    let (server, method) = (server.to_string(), method.to_string());
    tokio::spawn(async move {
        let Ok(client) = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(DELIVERY_TIMEOUT)
            .build()
        else {
            return;
        };
        let mut request = client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("X-Starlings-Event", "mcp");
        if let Some(secret) = secret {
            request = request.header(
                "X-Starlings-Signature",
                signature(secret.as_bytes(), &bytes),
            );
        }
        match request.body(bytes).send().await {
            Ok(response) if response.status().is_success() => {}
            Ok(response) => tracing::warn!(
                server,
                method,
                "MCP event webhook answered HTTP {}",
                response.status()
            ),
            Err(error) => tracing::warn!(
                server,
                method,
                "MCP event not delivered: {}",
                error.without_url()
            ),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_filtered_and_signed() {
        let mut config = McpEventsConfig::default();
        assert!(!config.delivers("notifications/tools/list_changed"));
        config.webhook_url = Some("http://127.0.0.1:9/hook".into());
        assert!(config.delivers("notifications/tools/list_changed"));
        assert!(!config.delivers("notifications/progress"));
        assert!(!config.delivers("tools/list"));
        config.events = vec!["resources/updated".into()];
        assert!(config.delivers("notifications/resources/updated"));
        assert!(!config.delivers("notifications/tools/list_changed"));
        config.webhook_url = Some("http://example.com/hook".into());
        assert!(config.validate().is_err());
        // RFC 4231 test case 2.
        assert_eq!(
            signature(b"Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        let event = body(
            "git",
            "notifications/resources/updated",
            &json!({"uri": "a"}),
        );
        assert_eq!(event["event"], "resources/updated");
        assert_eq!(event["data"]["uri"], "a");
    }
}
