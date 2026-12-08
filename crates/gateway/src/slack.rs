//! Slack: Socket Mode (`apps.connections.open`, an app-level token) for
//! events and button presses, the Web API (a bot token) for `chat.postMessage`
//! and `chat.update`.

use std::time::Duration;

use async_trait::async_trait;
use async_tungstenite::tungstenite::Message;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::platform::{Attachment, Button, Inbound, Platform, Sent, MAX_ATTACHMENT_BYTES};

/// The Web API's address.
pub const API: &str = "https://slack.com/api";

pub struct Slack {
    base: String,
    bot_token: String,
    app_token: String,
    http: reqwest::Client,
}

impl Slack {
    pub fn new(bot_token: String, app_token: String, base: Option<String>) -> Self {
        Self {
            base: base
                .unwrap_or_else(|| API.into())
                .trim_end_matches('/')
                .to_string(),
            bot_token,
            app_token,
            http: reqwest::Client::new(),
        }
    }

    async fn call(&self, method: &str, token: &str, body: Value) -> Result<Value, String> {
        let value: Value = self
            .http
            .post(format!("{}/{method}", self.base))
            .bearer_auth(token)
            .json(&body)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|_| format!("{method}: request failed"))?
            .json()
            .await
            .map_err(|_| format!("{method}: unreadable answer"))?;
        if value["ok"].as_bool() != Some(true) {
            return Err(format!(
                "{method}: {}",
                value["error"].as_str().unwrap_or("refused")
            ));
        }
        Ok(value)
    }

    /// The bot's name (`auth.test`).
    pub async fn whoami(&self) -> Result<String, String> {
        let me = self.call("auth.test", &self.bot_token, json!({})).await?;
        Ok(me["user"].as_str().unwrap_or("bot").to_string())
    }

    fn body(chat: &str, text: &str, buttons: &[Button]) -> Value {
        let mut body = json!({"channel": chat, "text": text});
        if !buttons.is_empty() {
            body["blocks"] = json!([
                {"type": "section", "text": {"type": "mrkdwn", "text": text}},
                {"type": "actions", "elements": buttons.iter().map(|button| json!({
                    "type": "button",
                    "text": {"type": "plain_text", "text": button.label},
                    "action_id": button.data,
                    "value": button.data,
                })).collect::<Vec<_>>()},
            ]);
        } else {
            body["blocks"] = json!([]);
        }
        body
    }

    async fn files(&self, event: &Value) -> Vec<Attachment> {
        let mut files = Vec::new();
        for file in event["files"].as_array().into_iter().flatten() {
            if file["size"].as_u64().unwrap_or(u64::MAX) as usize > MAX_ATTACHMENT_BYTES {
                continue;
            }
            let Some(url) = file["url_private_download"]
                .as_str()
                .or(file["url_private"].as_str())
            else {
                continue;
            };
            if let Ok(response) = self.http.get(url).bearer_auth(&self.bot_token).send().await {
                if let Ok(bytes) = response.bytes().await {
                    files.push(Attachment {
                        name: file["name"].as_str().unwrap_or("attachment").to_string(),
                        bytes: bytes.to_vec(),
                    });
                }
            }
        }
        files
    }

    async fn envelope(&self, envelope: &Value) -> Option<Inbound> {
        let payload = &envelope["payload"];
        match envelope["type"].as_str()? {
            "events_api" => {
                let event = &payload["event"];
                // Messages from bots (this one included) and edits are not
                // someone talking.
                if event["type"].as_str() != Some("message")
                    || event.get("bot_id").is_some()
                    || event["subtype"]
                        .as_str()
                        .is_some_and(|subtype| subtype != "file_share")
                {
                    return None;
                }
                Some(Inbound::Message {
                    chat: event["channel"].as_str()?.to_string(),
                    user: event["user"].as_str()?.to_string(),
                    text: event["text"].as_str().unwrap_or_default().to_string(),
                    attachments: self.files(event).await,
                })
            }
            "interactive" if payload["type"].as_str() == Some("block_actions") => {
                Some(Inbound::Button {
                    chat: payload["channel"]["id"].as_str()?.to_string(),
                    user: payload["user"]["id"].as_str()?.to_string(),
                    data: payload["actions"][0]["action_id"].as_str()?.to_string(),
                })
            }
            _ => None,
        }
    }
}

#[async_trait]
impl Platform for Slack {
    fn name(&self) -> &'static str {
        "slack"
    }
    fn edits(&self) -> bool {
        true
    }
    fn buttons(&self) -> bool {
        true
    }
    fn max_len(&self) -> usize {
        3000
    }

    async fn receive(&self, inbound: mpsc::Sender<Inbound>) -> Result<(), String> {
        let opened = self
            .call("apps.connections.open", &self.app_token, json!({}))
            .await?;
        let url = opened["url"].as_str().ok_or("no Socket Mode address")?;
        let mut socket = crate::net::websocket(url).await?;
        while let Some(message) = socket.next().await {
            let message = message.map_err(|error| error.to_string())?;
            let value: Value = match message {
                Message::Text(text) => match serde_json::from_str(&text) {
                    Ok(value) => value,
                    Err(_) => continue,
                },
                Message::Ping(data) => {
                    socket
                        .send(Message::Pong(data))
                        .await
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                Message::Close(_) => break,
                _ => continue,
            };
            if value["type"].as_str() == Some("disconnect") {
                return Err("Slack asked to reconnect".into());
            }
            // Every envelope is acknowledged, or Slack sends it again.
            if let Some(id) = value["envelope_id"].as_str() {
                let ack = json!({"envelope_id": id});
                socket
                    .send(Message::text(ack.to_string()))
                    .await
                    .map_err(|e| e.to_string())?;
            }
            if let Some(event) = self.envelope(&value).await {
                if inbound.send(event).await.is_err() {
                    return Ok(());
                }
            }
        }
        Err("the Socket Mode connection closed".into())
    }

    async fn send(&self, chat: &str, text: &str, buttons: &[Button]) -> Result<Sent, String> {
        let sent = self
            .call(
                "chat.postMessage",
                &self.bot_token,
                Self::body(chat, text, buttons),
            )
            .await?;
        Ok(Sent(sent["ts"].as_str().unwrap_or_default().to_string()))
    }

    async fn edit(
        &self,
        chat: &str,
        sent: &Sent,
        text: &str,
        buttons: &[Button],
    ) -> Result<(), String> {
        let mut body = Self::body(chat, text, buttons);
        body["ts"] = json!(sent.0);
        self.call("chat.update", &self.bot_token, body)
            .await
            .map(|_| ())
    }
}
