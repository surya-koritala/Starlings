//! What a chat platform does for the gateway: deliver what people send,
//! and send, edit and decorate messages. One implementation per platform
//! (`telegram.rs`, `discord.rs`, `slack.rs`, `email.rs`); a new platform
//! implements [`Platform`] and nothing else changes.

use async_trait::async_trait;
use tokio::sync::mpsc;

/// A file someone sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The name it was sent under (made safe before it is written).
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Largest attachment taken into a workspace.
pub const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

/// Something that arrived from a platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inbound {
    /// A message. Platforms drop messages from bots (their own included)
    /// before they get here.
    Message {
        /// The chat or channel (an email sender's address).
        chat: String,
        /// The person who sent it.
        user: String,
        text: String,
        attachments: Vec<Attachment>,
    },
    /// A button was pressed.
    Button {
        chat: String,
        user: String,
        /// The button's data (`approve:<request>` …).
        data: String,
    },
}

/// A button under a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub data: String,
}

/// A sent message, for later edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent(pub String);

/// A chat platform.
#[async_trait]
pub trait Platform: Send + Sync {
    /// `telegram`, `discord`, `slack`, `email`.
    fn name(&self) -> &'static str;
    /// Whether sent messages can be edited (streaming as edits).
    fn edits(&self) -> bool;
    /// Whether messages can carry buttons; otherwise replies are typed.
    fn buttons(&self) -> bool;
    /// Longest message text.
    fn max_len(&self) -> usize;
    /// Receive until the connection cannot be kept, sending what arrives.
    /// The caller restarts it after a pause.
    async fn receive(&self, inbound: mpsc::Sender<Inbound>) -> Result<(), String>;
    /// Send a message.
    async fn send(&self, chat: &str, text: &str, buttons: &[Button]) -> Result<Sent, String>;
    /// Replace a sent message's text and buttons.
    async fn edit(
        &self,
        chat: &str,
        sent: &Sent,
        text: &str,
        buttons: &[Button],
    ) -> Result<(), String>;
    /// Send an audio file (a spoken reply). A platform that cannot answers
    /// an error and the reply stays text only.
    async fn send_audio(&self, _chat: &str, _audio: &Attachment) -> Result<(), String> {
        Err(format!("{} replies are text only", self.name()))
    }
}

/// `text` cut into pieces of at most `max` bytes, at line ends where
/// possible.
pub fn split(text: &str, max: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut end = max;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let cut = rest[..end]
            .rfind('\n')
            .filter(|at| *at > max / 2)
            .unwrap_or(end);
        pieces.push(rest[..cut].to_string());
        rest = rest[cut..].trim_start_matches('\n');
    }
    if !rest.is_empty() || pieces.is_empty() {
        pieces.push(rest.to_string());
    }
    pieces
}

/// A file name safe to write in a workspace directory: no directories,
/// no leading dots, at most 100 bytes.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.');
    let mut end = cleaned.len().min(100);
    while !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    if cleaned[..end].is_empty() {
        "attachment".into()
    } else {
        cleaned[..end].to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_replies_split_at_line_ends_and_names_stay_in_the_directory() {
        let text = format!("{}\n{}", "a".repeat(30), "b".repeat(30));
        assert_eq!(split(&text, 40), vec!["a".repeat(30), "b".repeat(30)]);
        assert_eq!(split("short", 40), vec!["short"]);
        assert_eq!(split(&"é".repeat(30), 7).concat(), "é".repeat(30));
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("..hidden"), "hidden");
        assert_eq!(safe_name("my report (1).pdf"), "my_report__1_.pdf");
        assert_eq!(safe_name(""), "attachment");
    }
}
