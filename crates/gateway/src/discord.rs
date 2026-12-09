//! Discord: the bot gateway (WebSocket) for messages and button presses,
//! the REST API for sending and editing.

use std::time::Duration;

use async_trait::async_trait;
use async_tungstenite::tungstenite::Message;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::platform::{Attachment, Button, Inbound, Platform, Sent, MAX_ATTACHMENT_BYTES};

/// The REST API's address.
pub const API: &str = "https://discord.com/api/v10";
/// Guild messages, direct messages and message content.
const INTENTS: u64 = (1 << 9) | (1 << 12) | (1 << 15);

pub struct Discord {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Discord {
    pub fn new(token: String, base: Option<String>) -> Self {
        Self {
            base: base
                .unwrap_or_else(|| API.into())
                .trim_end_matches('/')
                .to_string(),
            token,
            http: reqwest::Client::new(),
        }
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header("Authorization", format!("Bot {}", self.token))
            .timeout(Duration::from_secs(30));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|_| format!("{path}: request failed"))?;
        let status = response.status();
        let value: Value = response.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(format!(
                "{path}: {status} {}",
                value["message"].as_str().unwrap_or("")
            ));
        }
        Ok(value)
    }

    /// The bot's user name (`/users/@me`).
    pub async fn whoami(&self) -> Result<String, String> {
        let me = self.call(reqwest::Method::GET, "/users/@me", None).await?;
        Ok(me["username"].as_str().unwrap_or("bot").to_string())
    }

    fn components(buttons: &[Button]) -> Value {
        if buttons.is_empty() {
            return json!([]);
        }
        json!([{"type": 1, "components": buttons
            .iter()
            .take(5)
            .map(|button| json!({"type": 2, "style": if button.data.starts_with("deny") { 4 } else { 1 }, "label": button.label, "custom_id": button.data}))
            .collect::<Vec<_>>()}])
    }

    async fn attachments(&self, message: &Value) -> Vec<Attachment> {
        let mut files = Vec::new();
        for file in message["attachments"].as_array().into_iter().flatten() {
            if file["size"].as_u64().unwrap_or(u64::MAX) as usize > MAX_ATTACHMENT_BYTES {
                continue;
            }
            let Some(url) = file["url"].as_str() else {
                continue;
            };
            if let Ok(response) = self.http.get(url).send().await {
                if let Ok(bytes) = response.bytes().await {
                    files.push(Attachment {
                        name: file["filename"]
                            .as_str()
                            .unwrap_or("attachment")
                            .to_string(),
                        bytes: bytes.to_vec(),
                    });
                }
            }
        }
        files
    }

    async fn event(&self, kind: &str, data: &Value, me: &str) -> Option<Inbound> {
        match kind {
            "MESSAGE_CREATE" => {
                let author = &data["author"];
                if author["bot"].as_bool() == Some(true) || author["id"].as_str() == Some(me) {
                    return None;
                }
                Some(Inbound::Message {
                    chat: data["channel_id"].as_str()?.to_string(),
                    user: author["id"].as_str()?.to_string(),
                    text: data["content"].as_str().unwrap_or_default().to_string(),
                    attachments: self.attachments(data).await,
                })
            }
            // A button press: acknowledge it (deferred update), then hand
            // it on.
            "INTERACTION_CREATE" if data["type"].as_u64() == Some(3) => {
                let id = data["id"].as_str()?;
                let token = data["token"].as_str()?;
                let _ = self
                    .call(
                        reqwest::Method::POST,
                        &format!("/interactions/{id}/{token}/callback"),
                        Some(json!({"type": 6})),
                    )
                    .await;
                let user = data["member"]["user"]["id"]
                    .as_str()
                    .or(data["user"]["id"].as_str())?;
                if data["member"]["user"]["bot"].as_bool() == Some(true)
                    || data["user"]["bot"].as_bool() == Some(true)
                {
                    return None;
                }
                Some(Inbound::Button {
                    chat: data["channel_id"].as_str()?.to_string(),
                    user: user.to_string(),
                    data: data["data"]["custom_id"].as_str()?.to_string(),
                })
            }
            _ => None,
        }
    }
}

#[async_trait]
impl Platform for Discord {
    fn name(&self) -> &'static str {
        "discord"
    }
    fn edits(&self) -> bool {
        true
    }
    fn buttons(&self) -> bool {
        true
    }
    fn max_len(&self) -> usize {
        2000
    }

    async fn receive(&self, inbound: mpsc::Sender<Inbound>) -> Result<(), String> {
        let gateway = self
            .call(reqwest::Method::GET, "/gateway/bot", None)
            .await?;
        let url = format!(
            "{}/?v=10&encoding=json",
            gateway["url"]
                .as_str()
                .ok_or("no gateway address")?
                .trim_end_matches('/')
        );
        let mut socket = crate::net::websocket(&url).await?;
        let text = |message: Message| match message {
            Message::Text(text) => serde_json::from_str::<Value>(&text).ok(),
            _ => None,
        };
        let hello = loop {
            match socket.next().await {
                Some(Ok(message)) => {
                    if let Some(value) = text(message) {
                        break value;
                    }
                }
                _ => return Err("the gateway closed before saying hello".into()),
            }
        };
        let beat =
            Duration::from_millis(hello["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250));
        let identify = json!({"op": 2, "d": {"token": self.token, "intents": INTENTS,
            "properties": {"os": std::env::consts::OS, "browser": "starlings", "device": "starlings"}}});
        socket
            .send(Message::text(identify.to_string()))
            .await
            .map_err(|e| e.to_string())?;
        let mut sequence = Value::Null;
        let mut me = String::new();
        let mut heartbeat = tokio::time::interval(beat);
        heartbeat.tick().await;
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    let beat = json!({"op": 1, "d": sequence});
                    socket.send(Message::text(beat.to_string())).await.map_err(|e| e.to_string())?;
                }
                message = socket.next() => {
                    let Some(Ok(message)) = message else { return Err("the gateway connection closed".into()) };
                    let Some(value) = text(message) else { continue };
                    if !value["s"].is_null() {
                        sequence = value["s"].clone();
                    }
                    match value["op"].as_u64() {
                        // Asked to reconnect, or the session is invalid.
                        Some(7 | 9) => return Err("the gateway asked to reconnect".into()),
                        Some(1) => {
                            let beat = json!({"op": 1, "d": sequence});
                            socket.send(Message::text(beat.to_string())).await.map_err(|e| e.to_string())?;
                        }
                        Some(0) => {
                            let kind = value["t"].as_str().unwrap_or_default();
                            if kind == "READY" {
                                me = value["d"]["user"]["id"].as_str().unwrap_or_default().to_string();
                            }
                            if let Some(event) = self.event(kind, &value["d"], &me).await {
                                if inbound.send(event).await.is_err() {
                                    return Ok(());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    async fn send(&self, chat: &str, text: &str, buttons: &[Button]) -> Result<Sent, String> {
        let message = self
            .call(
                reqwest::Method::POST,
                &format!("/channels/{chat}/messages"),
                Some(json!({"content": text, "components": Self::components(buttons)})),
            )
            .await?;
        Ok(Sent(message["id"].as_str().unwrap_or_default().to_string()))
    }

    async fn send_audio(&self, chat: &str, audio: &Attachment) -> Result<(), String> {
        let path = format!("/channels/{chat}/messages");
        let form = reqwest::multipart::Form::new()
            .text(
                "payload_json",
                json!({"attachments": [{"id": 0, "filename": audio.name}]}).to_string(),
            )
            .part(
                "files[0]",
                reqwest::multipart::Part::bytes(audio.bytes.clone()).file_name(audio.name.clone()),
            );
        let response = self
            .http
            .post(format!("{}{path}", self.base))
            .header("Authorization", format!("Bot {}", self.token))
            .multipart(form)
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|_| format!("{path}: request failed"))?;
        if !response.status().is_success() {
            return Err(format!("{path}: {}", response.status()));
        }
        Ok(())
    }

    async fn edit(
        &self,
        chat: &str,
        sent: &Sent,
        text: &str,
        buttons: &[Button],
    ) -> Result<(), String> {
        self.call(
            reqwest::Method::PATCH,
            &format!("/channels/{chat}/messages/{}", sent.0),
            Some(json!({"content": text, "components": Self::components(buttons)})),
        )
        .await
        .map(|_| ())
    }
}
