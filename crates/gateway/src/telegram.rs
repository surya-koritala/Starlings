//! Telegram through the Bot API: long polling (`getUpdates`), inline
//! keyboard buttons, `editMessageText` for streaming.

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::platform::{Attachment, Button, Inbound, Platform, Sent, MAX_ATTACHMENT_BYTES};

/// The Bot API's address.
pub const API: &str = "https://api.telegram.org";

pub struct Telegram {
    base: String,
    token: String,
    http: reqwest::Client,
    /// Seconds one `getUpdates` waits for something to arrive.
    pub poll_seconds: u64,
}

impl Telegram {
    pub fn new(token: String, base: Option<String>) -> Self {
        Self {
            base: base
                .unwrap_or_else(|| API.into())
                .trim_end_matches('/')
                .to_string(),
            token,
            http: reqwest::Client::new(),
            poll_seconds: 25,
        }
    }

    async fn call(&self, method: &str, body: Value) -> Result<Value, String> {
        let response = self
            .http
            .post(format!("{}/bot{}/{method}", self.base, self.token))
            .json(&body)
            .timeout(std::time::Duration::from_secs(self.poll_seconds + 15))
            .send()
            .await
            // The token is in the URL: never show reqwest's error text.
            .map_err(|error| {
                format!(
                    "{method}: {}",
                    if error.is_timeout() {
                        "timed out"
                    } else {
                        "request failed"
                    }
                )
            })?;
        let value: Value = response
            .json()
            .await
            .map_err(|_| format!("{method}: unreadable answer"))?;
        if value["ok"].as_bool() != Some(true) {
            return Err(format!(
                "{method}: {}",
                value["description"].as_str().unwrap_or("refused")
            ));
        }
        Ok(value["result"].clone())
    }

    /// Who the token belongs to (`getMe`): the bot's username.
    pub async fn whoami(&self) -> Result<String, String> {
        let me = self.call("getMe", json!({})).await?;
        Ok(me["username"].as_str().unwrap_or("bot").to_string())
    }

    async fn download(&self, file_id: &str, name: String, size: u64) -> Option<Attachment> {
        if size as usize > MAX_ATTACHMENT_BYTES {
            return None;
        }
        let file = self
            .call("getFile", json!({"file_id": file_id}))
            .await
            .ok()?;
        let path = file["file_path"].as_str()?;
        let bytes = self
            .http
            .get(format!("{}/file/bot{}/{path}", self.base, self.token))
            .send()
            .await
            .ok()?
            .bytes()
            .await
            .ok()?;
        (bytes.len() <= MAX_ATTACHMENT_BYTES).then(|| Attachment {
            name,
            bytes: bytes.to_vec(),
        })
    }

    fn markup(buttons: &[Button]) -> Value {
        json!({"inline_keyboard": [buttons
            .iter()
            .map(|button| json!({"text": button.label, "callback_data": button.data}))
            .collect::<Vec<_>>()]})
    }
}

#[async_trait]
impl Platform for Telegram {
    fn name(&self) -> &'static str {
        "telegram"
    }
    fn edits(&self) -> bool {
        true
    }
    fn buttons(&self) -> bool {
        true
    }
    fn max_len(&self) -> usize {
        4096
    }

    async fn receive(&self, inbound: mpsc::Sender<Inbound>) -> Result<(), String> {
        let mut offset: i64 = 0;
        loop {
            let updates = self
                .call(
                    "getUpdates",
                    json!({"offset": offset, "timeout": self.poll_seconds, "allowed_updates": ["message", "callback_query"]}),
                )
                .await?;
            for update in updates.as_array().into_iter().flatten() {
                offset = offset.max(update["update_id"].as_i64().unwrap_or(0) + 1);
                if let Some(query) = update.get("callback_query") {
                    // Acknowledge at once so the button stops spinning.
                    let _ = self
                        .call(
                            "answerCallbackQuery",
                            json!({"callback_query_id": query["id"]}),
                        )
                        .await;
                    if query["from"]["is_bot"].as_bool() == Some(true) {
                        continue;
                    }
                    let event = Inbound::Button {
                        chat: query["message"]["chat"]["id"].to_string(),
                        user: query["from"]["id"].to_string(),
                        data: query["data"].as_str().unwrap_or_default().to_string(),
                    };
                    if inbound.send(event).await.is_err() {
                        return Ok(());
                    }
                    continue;
                }
                let Some(message) = update.get("message") else {
                    continue;
                };
                if message["from"]["is_bot"].as_bool() != Some(false) {
                    continue;
                }
                let mut attachments = Vec::new();
                if let Some(document) = message.get("document") {
                    let name = document["file_name"]
                        .as_str()
                        .unwrap_or("document")
                        .to_string();
                    attachments.extend(
                        self.download(
                            document["file_id"].as_str().unwrap_or_default(),
                            name,
                            document["file_size"].as_u64().unwrap_or(0),
                        )
                        .await,
                    );
                }
                if let Some(photo) = message["photo"].as_array().and_then(|sizes| sizes.last()) {
                    attachments.extend(
                        self.download(
                            photo["file_id"].as_str().unwrap_or_default(),
                            "photo.jpg".into(),
                            photo["file_size"].as_u64().unwrap_or(0),
                        )
                        .await,
                    );
                }
                // Voice notes and audio files, transcribed by the gateway
                // when `[voice] voice_messages` is on.
                for (field, default_name) in [("voice", "voice.ogg"), ("audio", "audio.mp3")] {
                    if let Some(file) = message.get(field) {
                        let name = file["file_name"]
                            .as_str()
                            .unwrap_or(default_name)
                            .to_string();
                        attachments.extend(
                            self.download(
                                file["file_id"].as_str().unwrap_or_default(),
                                name,
                                file["file_size"].as_u64().unwrap_or(0),
                            )
                            .await,
                        );
                    }
                }
                let text = message["text"]
                    .as_str()
                    .or(message["caption"].as_str())
                    .unwrap_or_default();
                let event = Inbound::Message {
                    chat: message["chat"]["id"].to_string(),
                    user: message["from"]["id"].to_string(),
                    text: text.to_string(),
                    attachments,
                };
                if inbound.send(event).await.is_err() {
                    return Ok(());
                }
            }
        }
    }

    async fn send(&self, chat: &str, text: &str, buttons: &[Button]) -> Result<Sent, String> {
        let mut body = json!({"chat_id": chat, "text": text});
        if !buttons.is_empty() {
            body["reply_markup"] = Self::markup(buttons);
        }
        let message = self.call("sendMessage", body).await?;
        Ok(Sent(message["message_id"].to_string()))
    }

    async fn send_audio(&self, chat: &str, audio: &Attachment) -> Result<(), String> {
        // Telegram shows OGG/Opus as a voice note; other formats as audio.
        let voice_note = audio.name.ends_with(".ogg") || audio.name.ends_with(".opus");
        let (method, field) = if voice_note {
            ("sendVoice", "voice")
        } else {
            ("sendAudio", "audio")
        };
        let form = reqwest::multipart::Form::new()
            .text("chat_id", chat.to_string())
            .part(
                field,
                reqwest::multipart::Part::bytes(audio.bytes.clone()).file_name(audio.name.clone()),
            );
        let response = self
            .http
            .post(format!("{}/bot{}/{method}", self.base, self.token))
            .multipart(form)
            .timeout(std::time::Duration::from_secs(120))
            .send()
            .await
            .map_err(|_| format!("{method}: request failed"))?;
        let value: Value = response
            .json()
            .await
            .map_err(|_| format!("{method}: unreadable answer"))?;
        if value["ok"].as_bool() != Some(true) {
            return Err(format!(
                "{method}: {}",
                value["description"].as_str().unwrap_or("refused")
            ));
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
        let body = json!({
            "chat_id": chat,
            "message_id": sent.0.parse::<i64>().unwrap_or_default(),
            "text": text,
            "reply_markup": Self::markup(buttons),
        });
        match self.call("editMessageText", body).await {
            // Telegram refuses an edit that changes nothing; that is fine.
            Err(error) if error.contains("not modified") => Ok(()),
            other => other.map(|_| ()),
        }
    }
}
