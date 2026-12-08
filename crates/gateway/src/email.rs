//! Email: IMAP polling of the inbox for new mail, SMTP for replies. Each
//! sender is a chat. Mail cannot be edited and has no buttons, so a reply
//! is sent when the answer is complete and approvals are typed replies
//! that must repeat a one-time token only the owner's mailbox received.
//! Mail the receiving server did not authenticate (SPF, DKIM or DMARC) is
//! ignored unless `require_authenticated` is off, so a forged sender
//! address is not enough to talk to the agent.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::config::EmailPlatform;
use crate::net::{self, BoxStream};
use crate::platform::{Attachment, Button, Inbound, Platform, Sent, MAX_ATTACHMENT_BYTES};

pub struct Email {
    config: EmailPlatform,
    password: String,
    /// Sender → (subject, message id) of the last mail, for threading.
    threads: Mutex<HashMap<String, (String, String)>>,
}

type Conn = BufReader<BoxStream>;

async fn line(conn: &mut Conn) -> Result<String, String> {
    let mut line = String::new();
    let read = conn
        .read_line(&mut line)
        .await
        .map_err(|error| error.to_string())?;
    if read == 0 {
        return Err("the server closed the connection".into());
    }
    Ok(line)
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Send an IMAP command; returns the untagged lines and literals, or the
/// server's refusal.
async fn imap(conn: &mut Conn, tag: &str, command: &str) -> Result<Vec<String>, String> {
    conn.get_mut()
        .write_all(format!("{tag} {command}\r\n").as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    let mut lines = Vec::new();
    loop {
        let mut text = line(conn).await?;
        // A literal `{n}` at the end of a line: n bytes follow.
        while let Some(size) = text
            .trim_end()
            .strip_suffix('}')
            .and_then(|rest| rest.rsplit_once('{'))
            .and_then(|(_, size)| size.parse::<usize>().ok())
        {
            let mut literal = vec![0; size];
            conn.read_exact(&mut literal)
                .await
                .map_err(|error| error.to_string())?;
            lines.push(String::from_utf8_lossy(&literal).into_owned());
            text = line(conn).await?;
        }
        if let Some(status) = text.strip_prefix(&format!("{tag} ")) {
            return if status.starts_with("OK") {
                Ok(lines)
            } else {
                // Never echo the command: a LOGIN carries the password.
                Err(format!("IMAP: {}", status.trim()))
            };
        }
        lines.push(text);
    }
}

/// Read an SMTP reply; `Err` unless its code starts with `want`.
async fn smtp_reply(conn: &mut Conn, want: char) -> Result<String, String> {
    loop {
        let text = line(conn).await?;
        if text.len() < 4 || text.as_bytes()[3] != b'-' {
            return if text.starts_with(want) {
                Ok(text)
            } else {
                Err(format!("SMTP: {}", text.trim()))
            };
        }
    }
}

async fn smtp(conn: &mut Conn, command: &str, want: char) -> Result<String, String> {
    conn.get_mut()
        .write_all(format!("{command}\r\n").as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    smtp_reply(conn, want).await
}

/// Unfolded headers and the body of a MIME entity.
fn headers(entity: &str) -> (Vec<(String, String)>, &str) {
    let (head, body) = entity
        .split_once("\r\n\r\n")
        .or_else(|| entity.split_once("\n\n"))
        .unwrap_or((entity, ""));
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in head.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = headers.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
        } else if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    (headers, body)
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn parameter(value: &str, name: &str) -> Option<String> {
    value.split(';').skip(1).find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().trim_matches('"').to_string())
    })
}

fn decode(body: &str, encoding: Option<&str>) -> Vec<u8> {
    match encoding.map(str::to_ascii_lowercase).as_deref() {
        Some("base64") => {
            let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
            base64::engine::general_purpose::STANDARD
                .decode(compact)
                .unwrap_or_default()
        }
        Some("quoted-printable") => {
            let mut out = Vec::new();
            let bytes = body.replace("=\r\n", "").replace("=\n", "");
            let bytes = bytes.as_bytes();
            let mut index = 0;
            while index < bytes.len() {
                if bytes[index] == b'=' && index + 2 < bytes.len() {
                    if let Ok(byte) = u8::from_str_radix(
                        &String::from_utf8_lossy(&bytes[index + 1..index + 3]),
                        16,
                    ) {
                        out.push(byte);
                        index += 3;
                        continue;
                    }
                }
                out.push(bytes[index]);
                index += 1;
            }
            out
        }
        _ => body.as_bytes().to_vec(),
    }
}

/// The plain text and the attachments of a MIME entity.
fn parts(entity: &str, text: &mut Option<String>, files: &mut Vec<Attachment>, depth: usize) {
    let (headers, body) = headers(entity);
    let kind = header(&headers, "content-type").unwrap_or("text/plain");
    let encoding = header(&headers, "content-transfer-encoding");
    if kind.to_ascii_lowercase().starts_with("multipart/") && depth < 8 {
        if let Some(boundary) = parameter(kind, "boundary") {
            let delimiter = format!("--{boundary}");
            for part in body.split(&delimiter).skip(1) {
                if part.starts_with("--") {
                    break;
                }
                parts(
                    part.trim_start_matches(['\r', '\n']),
                    text,
                    files,
                    depth + 1,
                );
            }
        }
        return;
    }
    let name = header(&headers, "content-disposition")
        .and_then(|value| parameter(value, "filename"))
        .or_else(|| parameter(kind, "name"));
    match name {
        Some(name) => {
            let bytes = decode(body, encoding);
            if bytes.len() <= MAX_ATTACHMENT_BYTES {
                files.push(Attachment { name, bytes });
            }
        }
        None if text.is_none() && kind.to_ascii_lowercase().starts_with("text/plain") => {
            *text = Some(String::from_utf8_lossy(&decode(body, encoding)).into_owned());
        }
        None => {}
    }
}

/// The new part of a reply: up to the first quoted line or "On … wrote:".
fn fresh_text(text: &str) -> String {
    let mut kept = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('>') || (trimmed.starts_with("On ") && trimmed.ends_with("wrote:")) {
            break;
        }
        kept.push(line);
    }
    kept.join("\n").trim().to_string()
}

fn address(value: &str) -> String {
    value
        .rsplit_once('<')
        .and_then(|(_, rest)| rest.split_once('>'))
        .map_or(value, |(address, _)| address)
        .trim()
        .to_ascii_lowercase()
}

/// A received mail as the gateway sees it, or `None` to ignore it.
pub struct Mail {
    pub from: String,
    pub subject: String,
    pub message_id: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
}

/// Read a raw message. Mail from `own` address, automatic mail and (with
/// `require_authenticated`) mail the receiving server did not
/// authenticate is ignored.
pub fn parse(raw: &str, own: &str, require_authenticated: bool) -> Option<Mail> {
    let (top, _) = headers(raw);
    let from = address(header(&top, "from")?);
    if from == own.to_ascii_lowercase()
        || header(&top, "auto-submitted").is_some_and(|value| !value.eq_ignore_ascii_case("no"))
    {
        return None;
    }
    if require_authenticated {
        // The receiving server adds its result on top.
        let results = header(&top, "authentication-results")?.to_ascii_lowercase();
        if !["dmarc=pass", "dkim=pass", "spf=pass"]
            .iter()
            .any(|pass| results.contains(pass))
        {
            return None;
        }
    }
    let (mut text, mut attachments) = (None, Vec::new());
    parts(raw, &mut text, &mut attachments, 0);
    Some(Mail {
        from,
        subject: header(&top, "subject").unwrap_or("").to_string(),
        message_id: header(&top, "message-id").unwrap_or("").to_string(),
        text: fresh_text(&text.unwrap_or_default()),
        attachments,
    })
}

impl Email {
    pub fn new(config: EmailPlatform, password: String) -> Self {
        Self {
            config,
            password,
            threads: Mutex::new(HashMap::new()),
        }
    }

    fn user(&self) -> &str {
        self.config
            .username
            .as_deref()
            .unwrap_or(&self.config.address)
    }

    /// Log in to IMAP and SMTP once, to check the settings.
    pub async fn check(&self) -> Result<(), String> {
        let mut conn = self.imap_login().await?;
        let _ = imap(&mut conn, "z", "LOGOUT").await;
        let mut conn = self.smtp_login().await?;
        let _ = smtp(&mut conn, "QUIT", '2').await;
        Ok(())
    }

    async fn imap_login(&self) -> Result<Conn, String> {
        let secure = self.config.imap_security != "plain";
        let mut conn = BufReader::new(
            net::connect(&self.config.imap_host, self.config.imap_port, secure).await?,
        );
        let greeting = line(&mut conn).await?;
        if !greeting.starts_with("* OK") {
            return Err(format!("IMAP: {}", greeting.trim()));
        }
        imap(
            &mut conn,
            "a1",
            &format!("LOGIN {} {}", quote(self.user()), quote(&self.password)),
        )
        .await?;
        Ok(conn)
    }

    async fn smtp_login(&self) -> Result<Conn, String> {
        let security = self.config.smtp_security.as_str();
        let host = &self.config.smtp_host;
        let mut conn =
            BufReader::new(net::connect(host, self.config.smtp_port, security == "tls").await?);
        smtp_reply(&mut conn, '2').await?;
        smtp(&mut conn, "EHLO starlings", '2').await?;
        if security == "starttls" {
            smtp(&mut conn, "STARTTLS", '2').await?;
            conn = BufReader::new(net::tls(conn.into_inner(), host).await?);
            smtp(&mut conn, "EHLO starlings", '2').await?;
        }
        if !self.password.is_empty() {
            let plain = base64::engine::general_purpose::STANDARD.encode(format!(
                "\0{}\0{}",
                self.user(),
                self.password
            ));
            smtp(&mut conn, &format!("AUTH PLAIN {plain}"), '2').await?;
        }
        Ok(conn)
    }

    /// Fetch unseen mail once and mark it seen.
    pub async fn poll(&self) -> Result<Vec<Mail>, String> {
        let mut conn = self.imap_login().await?;
        imap(&mut conn, "a2", "SELECT INBOX").await?;
        let found = imap(&mut conn, "a3", "UID SEARCH UNSEEN").await?;
        let uids: Vec<String> = found
            .iter()
            .filter_map(|line| line.strip_prefix("* SEARCH"))
            .flat_map(|rest| {
                rest.split_whitespace()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut mails = Vec::new();
        for (index, uid) in uids.iter().enumerate().take(50) {
            let fetched = imap(
                &mut conn,
                &format!("f{index}"),
                &format!("UID FETCH {uid} (BODY.PEEK[])"),
            )
            .await?;
            imap(
                &mut conn,
                &format!("s{index}"),
                &format!("UID STORE {uid} +FLAGS (\\Seen)"),
            )
            .await?;
            // The literal is the second element: the `* n FETCH` line, then it.
            if let Some(mail) = fetched
                .iter()
                .find(|part| !part.starts_with('*') && part.contains(':'))
                .and_then(|raw| parse(raw, &self.config.address, self.config.require_authenticated))
            {
                mails.push(mail);
            }
        }
        let _ = imap(&mut conn, "z", "LOGOUT").await;
        Ok(mails)
    }
}

#[async_trait]
impl Platform for Email {
    fn name(&self) -> &'static str {
        "email"
    }
    fn edits(&self) -> bool {
        false
    }
    fn buttons(&self) -> bool {
        false
    }
    fn max_len(&self) -> usize {
        100_000
    }

    async fn receive(&self, inbound: mpsc::Sender<Inbound>) -> Result<(), String> {
        loop {
            for mail in self.poll().await? {
                self.threads
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(
                        mail.from.clone(),
                        (mail.subject.clone(), mail.message_id.clone()),
                    );
                let text = if mail.text.is_empty() && mail.subject.trim_start().starts_with('/') {
                    mail.subject.clone()
                } else {
                    mail.text
                };
                let event = Inbound::Message {
                    chat: mail.from.clone(),
                    user: mail.from,
                    text,
                    attachments: mail.attachments,
                };
                if inbound.send(event).await.is_err() {
                    return Ok(());
                }
            }
            tokio::time::sleep(Duration::from_secs(self.config.poll_seconds.max(1))).await;
        }
    }

    async fn send(&self, chat: &str, text: &str, _buttons: &[Button]) -> Result<Sent, String> {
        let (subject, reply_to) = self
            .threads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(chat)
            .cloned()
            .unwrap_or_else(|| ("Starlings".into(), String::new()));
        let subject = if subject.to_ascii_lowercase().starts_with("re:") {
            subject
        } else {
            format!("Re: {subject}")
        };
        let id = format!("<{}@starlings>", uuid::Uuid::new_v4());
        let mut message = format!(
            "From: {}\r\nTo: {chat}\r\nSubject: {}\r\nDate: {}\r\nMessage-ID: {id}\r\nAuto-Submitted: auto-replied\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n",
            self.config.address,
            subject.replace(['\r', '\n'], " "),
            chrono::Utc::now().to_rfc2822(),
        );
        if !reply_to.is_empty() {
            message.push_str(&format!(
                "In-Reply-To: {reply_to}\r\nReferences: {reply_to}\r\n"
            ));
        }
        message.push_str("\r\n");
        let encoded = base64::engine::general_purpose::STANDARD.encode(text);
        for chunk in encoded.as_bytes().chunks(76) {
            message.push_str(&String::from_utf8_lossy(chunk));
            message.push_str("\r\n");
        }
        let recipient = address(chat);
        if recipient.contains(['\r', '\n', '>', '<']) || !recipient.contains('@') {
            return Err(format!("'{chat}' is not an address"));
        }
        let mut conn = self.smtp_login().await?;
        smtp(
            &mut conn,
            &format!("MAIL FROM:<{}>", self.config.address),
            '2',
        )
        .await?;
        smtp(&mut conn, &format!("RCPT TO:<{recipient}>"), '2').await?;
        smtp(&mut conn, "DATA", '3').await?;
        smtp(&mut conn, &format!("{message}."), '2').await?;
        let _ = smtp(&mut conn, "QUIT", '2').await;
        Ok(Sent(id))
    }

    async fn edit(
        &self,
        _chat: &str,
        _sent: &Sent,
        _text: &str,
        _buttons: &[Button],
    ) -> Result<(), String> {
        Err("mail cannot be edited".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_is_parsed_into_new_text_and_attachments() {
        let raw = "Authentication-Results: mx.example; spf=pass smtp.mailfrom=owner@example.com\r\n\
From: Owner <Owner@Example.com>\r\nSubject: hello\r\nMessage-ID: <m1@example.com>\r\n\
Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\r\nWhat is in the file=3F\r\n\r\nOn Mon, someone wrote:\r\n> old\r\n\
--b1\r\nContent-Type: text/csv; name=\"data.csv\"\r\nContent-Disposition: attachment; filename=\"data.csv\"\r\n\
Content-Transfer-Encoding: base64\r\n\r\nYSxiCjEsMgo=\r\n--b1--\r\n";
        let mail = parse(raw, "bot@example.com", true).unwrap();
        assert_eq!(mail.from, "owner@example.com");
        assert_eq!(mail.text, "What is in the file?");
        assert_eq!(
            mail.attachments,
            vec![Attachment {
                name: "data.csv".into(),
                bytes: b"a,b\n1,2\n".to_vec()
            }]
        );
        // Unauthenticated, automatic or own mail is ignored.
        let forged = raw.replace("spf=pass", "spf=fail");
        assert!(parse(&forged, "bot@example.com", true).is_none());
        assert!(parse(&forged, "bot@example.com", false).is_some());
        assert!(parse(
            &format!("Auto-Submitted: auto-replied\r\n{raw}"),
            "x@y",
            true
        )
        .is_none());
        assert!(parse(raw, "owner@example.com", true).is_none());
    }
}
