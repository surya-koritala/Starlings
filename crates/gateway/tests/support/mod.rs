//! Local mocks of the chat platforms' APIs, and a gateway on a real kernel
//! with a scripted model. Nothing here leaves loopback.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use async_tungstenite::tungstenite::Message;
use base64::Engine as _;
use futures_util::StreamExt;
use gateway::config::{ChatPlatform, EmailPlatform, GatewayConfig};
use gateway::platform::Platform;
use gateway::Gateway;
use harness_server::{ConversationHub, HubConfig};
use kernel::AgentKernelImpl;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Request, Respond, ResponseTemplate};

use crate::common;

/// A message the gateway sent or edited.
#[derive(Debug, Clone)]
pub struct Out {
    pub text: String,
    pub buttons: Vec<String>,
    pub edit: bool,
}

/// A platform's API as the test drives it.
#[async_trait]
pub trait Mock: Send + Sync {
    /// `user` writes `text` in the shared chat.
    async fn message(&self, user: &str, text: &str);
    /// `user` presses the button carrying `data`.
    async fn press(&self, user: &str, data: &str);
    /// Everything the gateway sent and edited, in order.
    async fn outbox(&self) -> Vec<Out>;
    /// The gateway's client of this API.
    fn platform(&self) -> Arc<dyn Platform>;
    fn name(&self) -> &'static str;
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap()
}

/// Answers `make(n)` with n = 1, 2, …
struct Counter<F>(AtomicU64, F);

impl<F: Fn(u64) -> Value + Send + Sync> Respond for Counter<F> {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        ResponseTemplate::new(200).set_body_json((self.1)(n))
    }
}

fn counter<F: Fn(u64) -> Value + Send + Sync + 'static>(make: F) -> Counter<F> {
    Counter(AtomicU64::new(0), make)
}

async fn requests(server: &wiremock::MockServer) -> Vec<(String, Value)> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|request| {
            (
                request.url.path().to_string(),
                request.body_json().unwrap_or(Value::Null),
            )
        })
        .collect()
}

// ---------------------------------------------------------------- Telegram

/// The Bot API: `getUpdates` hands out what the test queued.
pub struct TelegramMock {
    pub server: wiremock::MockServer,
    updates: Arc<Mutex<VecDeque<Value>>>,
    next: AtomicU64,
    pub chat: i64,
}

struct Updates(Arc<Mutex<VecDeque<Value>>>);

impl Respond for Updates {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let batch: Vec<Value> = lock(&self.0).drain(..).collect();
        let empty = batch.is_empty();
        let response =
            ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": batch}));
        if empty {
            response.set_delay(Duration::from_millis(20))
        } else {
            response
        }
    }
}

impl TelegramMock {
    pub async fn start() -> Self {
        let server = wiremock::MockServer::start().await;
        let updates = Arc::new(Mutex::new(VecDeque::new()));
        wiremock::Mock::given(path("/botTOKEN/getUpdates"))
            .respond_with(Updates(Arc::clone(&updates)))
            .mount(&server)
            .await;
        wiremock::Mock::given(path("/botTOKEN/sendMessage"))
            .respond_with(counter(
                |n| json!({"ok": true, "result": {"message_id": n}}),
            ))
            .mount(&server)
            .await;
        for method_name in ["editMessageText", "answerCallbackQuery", "getMe"] {
            wiremock::Mock::given(path(format!("/botTOKEN/{method_name}")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"ok": true, "result": {"username": "starbot"}})),
                )
                .mount(&server)
                .await;
        }
        Self {
            server,
            updates,
            next: AtomicU64::new(1),
            chat: -500,
        }
    }

    /// Deliver a raw `message` update.
    pub fn push_message(&self, update: Value) {
        self.push(update);
    }

    fn push(&self, update: Value) {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let mut update = update;
        update["update_id"] = json!(id);
        lock(&self.updates).push_back(update);
    }
}

#[async_trait]
impl Mock for TelegramMock {
    async fn message(&self, user: &str, text: &str) {
        let user: i64 = user.parse().unwrap();
        self.push(
            json!({"message": {"message_id": 1, "chat": {"id": self.chat, "type": "group"},
            "from": {"id": user, "is_bot": false}, "text": text}}),
        );
    }
    async fn press(&self, user: &str, data: &str) {
        let user: i64 = user.parse().unwrap();
        self.push(
            json!({"callback_query": {"id": "cb", "from": {"id": user, "is_bot": false},
            "message": {"message_id": 1, "chat": {"id": self.chat}}, "data": data}}),
        );
    }
    async fn outbox(&self) -> Vec<Out> {
        requests(&self.server)
            .await
            .into_iter()
            .filter(|(path, _)| {
                path.ends_with("/sendMessage") || path.ends_with("/editMessageText")
            })
            .map(|(path, body)| Out {
                text: body["text"].as_str().unwrap_or_default().to_string(),
                buttons: body["reply_markup"]["inline_keyboard"][0]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|button| button["callback_data"].as_str().map(str::to_string))
                    .collect(),
                edit: path.ends_with("/editMessageText"),
            })
            .collect()
    }
    fn platform(&self) -> Arc<dyn Platform> {
        Arc::new(gateway::telegram::Telegram::new(
            "TOKEN".into(),
            Some(self.server.uri()),
        ))
    }
    fn name(&self) -> &'static str {
        "telegram"
    }
}

// ------------------------------------------------------- WebSocket servers

/// A WebSocket server for one client: sends `greeting`; after the client's
/// first message sends `ready`; then sends every queued event. Counts the
/// client's messages.
async fn websocket_server(
    greeting: Value,
    ready: Option<Value>,
) -> (String, mpsc::UnboundedSender<Value>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let (sender, mut events) = mpsc::unbounded_channel::<Value>();
    let received = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&received);
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = async_tungstenite::tokio::accept_async(stream)
            .await
            .unwrap();
        socket
            .send(Message::text(greeting.to_string()))
            .await
            .unwrap();
        if let Some(ready) = ready {
            let _ = socket.next().await;
            counted.fetch_add(1, Ordering::SeqCst);
            socket.send(Message::text(ready.to_string())).await.unwrap();
        }
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Some(event) => socket.send(Message::text(event.to_string())).await.unwrap(),
                    None => break,
                },
                message = socket.next() => match message {
                    Some(Ok(_)) => { counted.fetch_add(1, Ordering::SeqCst); }
                    _ => break,
                },
            }
        }
    });
    (url, sender, received)
}

// ----------------------------------------------------------------- Discord

pub struct DiscordMock {
    pub server: wiremock::MockServer,
    events: mpsc::UnboundedSender<Value>,
    sequence: AtomicU64,
}

impl DiscordMock {
    pub async fn start() -> Self {
        let (url, events, _) = websocket_server(
            json!({"op": 10, "d": {"heartbeat_interval": 45000}}),
            Some(json!({"op": 0, "t": "READY", "s": 1, "d": {"user": {"id": "999"}}})),
        )
        .await;
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(path("/gateway/bot"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"url": url})))
            .mount(&server)
            .await;
        wiremock::Mock::given(method("POST"))
            .and(path_regex(r"^/channels/[^/]+/messages$"))
            .respond_with(counter(|n| json!({"id": format!("m{n}")})))
            .mount(&server)
            .await;
        wiremock::Mock::given(method("PATCH"))
            .and(path_regex(r"^/channels/[^/]+/messages/[^/]+$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "edited"})))
            .mount(&server)
            .await;
        wiremock::Mock::given(path_regex(r"^/interactions/"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        wiremock::Mock::given(path("/users/@me"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"username": "starbot"})))
            .mount(&server)
            .await;
        Self {
            server,
            events,
            sequence: AtomicU64::new(2),
        }
    }

    fn dispatch(&self, kind: &str, data: Value) {
        let s = self.sequence.fetch_add(1, Ordering::SeqCst);
        self.events
            .send(json!({"op": 0, "t": kind, "s": s, "d": data}))
            .unwrap();
    }
}

#[async_trait]
impl Mock for DiscordMock {
    async fn message(&self, user: &str, text: &str) {
        self.dispatch(
            "MESSAGE_CREATE",
            json!({"channel_id": "c1", "author": {"id": user}, "content": text, "attachments": []}),
        );
    }
    async fn press(&self, user: &str, data: &str) {
        self.dispatch(
            "INTERACTION_CREATE",
            json!({"type": 3, "id": "i1", "token": "t1", "channel_id": "c1", "member": {"user": {"id": user}}, "data": {"custom_id": data}}),
        );
    }
    async fn outbox(&self) -> Vec<Out> {
        requests(&self.server)
            .await
            .into_iter()
            .filter(|(path, _)| path.starts_with("/channels/"))
            .map(|(path, body)| Out {
                text: body["content"].as_str().unwrap_or_default().to_string(),
                buttons: body["components"][0]["components"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|button| button["custom_id"].as_str().map(str::to_string))
                    .collect(),
                edit: path.matches('/').count() == 4,
            })
            .collect()
    }
    fn platform(&self) -> Arc<dyn Platform> {
        Arc::new(gateway::discord::Discord::new(
            "TOKEN".into(),
            Some(self.server.uri()),
        ))
    }
    fn name(&self) -> &'static str {
        "discord"
    }
}

// ------------------------------------------------------------------- Slack

pub struct SlackMock {
    pub server: wiremock::MockServer,
    events: mpsc::UnboundedSender<Value>,
    /// Messages the gateway sent on the socket: acknowledgements.
    pub acks: Arc<AtomicUsize>,
    envelope: AtomicU64,
}

impl SlackMock {
    pub async fn start() -> Self {
        let (url, events, acks) = websocket_server(json!({"type": "hello"}), None).await;
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(path("/apps.connections.open"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true, "url": url})))
            .mount(&server)
            .await;
        wiremock::Mock::given(path("/chat.postMessage"))
            .respond_with(counter(|n| json!({"ok": true, "ts": format!("{n}.0")})))
            .mount(&server)
            .await;
        for name in ["/chat.update", "/auth.test"] {
            wiremock::Mock::given(path(name))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"ok": true, "user": "starbot"})),
                )
                .mount(&server)
                .await;
        }
        Self {
            server,
            events,
            acks,
            envelope: AtomicU64::new(1),
        }
    }

    fn envelope(&self, kind: &str, payload: Value) {
        let id = self.envelope.fetch_add(1, Ordering::SeqCst);
        self.events
            .send(json!({"envelope_id": format!("e{id}"), "type": kind, "payload": payload}))
            .unwrap();
    }
}

#[async_trait]
impl Mock for SlackMock {
    async fn message(&self, user: &str, text: &str) {
        self.envelope(
            "events_api",
            json!({"event": {"type": "message", "user": user, "channel": "C1", "text": text}}),
        );
    }
    async fn press(&self, user: &str, data: &str) {
        self.envelope(
            "interactive",
            json!({"type": "block_actions", "user": {"id": user}, "channel": {"id": "C1"}, "actions": [{"action_id": data}]}),
        );
    }
    async fn outbox(&self) -> Vec<Out> {
        requests(&self.server)
            .await
            .into_iter()
            .filter(|(path, _)| path == "/chat.postMessage" || path == "/chat.update")
            .map(|(path, body)| Out {
                text: body["text"].as_str().unwrap_or_default().to_string(),
                buttons: body["blocks"][1]["elements"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|button| button["action_id"].as_str().map(str::to_string))
                    .collect(),
                edit: path == "/chat.update",
            })
            .collect()
    }
    fn platform(&self) -> Arc<dyn Platform> {
        Arc::new(gateway::slack::Slack::new(
            "BOT".into(),
            "APP".into(),
            Some(self.server.uri()),
        ))
    }
    fn name(&self) -> &'static str {
        "slack"
    }
}

// ------------------------------------------------------------------- Email

/// An IMAP inbox and an SMTP server on loopback.
pub struct EmailMock {
    inbox: Arc<Mutex<Vec<(u32, String, bool)>>>,
    sent: Arc<Mutex<Vec<String>>>,
    pub config: EmailPlatform,
}

async fn imap_session(stream: tokio::net::TcpStream, inbox: Arc<Mutex<Vec<(u32, String, bool)>>>) {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    write.write_all(b"* OK ready\r\n").await.unwrap();
    let mut line = String::new();
    while read.read_line(&mut line).await.unwrap_or(0) > 0 {
        let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        line.clear();
        let (tag, command) = (words[0].clone(), words[1..].join(" "));
        let reply = if command.starts_with("UID SEARCH") {
            let unseen: Vec<String> = lock(&inbox)
                .iter()
                .filter(|(_, _, seen)| !seen)
                .map(|(uid, _, _)| uid.to_string())
                .collect();
            format!("* SEARCH {}\r\n{tag} OK\r\n", unseen.join(" "))
        } else if command.starts_with("UID FETCH") {
            let uid: u32 = words[3].parse().unwrap();
            let raw = lock(&inbox)
                .iter()
                .find(|(id, _, _)| *id == uid)
                .map(|(_, raw, _)| raw.clone())
                .unwrap();
            format!(
                "* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n{raw})\r\n{tag} OK\r\n",
                raw.len()
            )
        } else if command.starts_with("UID STORE") {
            let uid: u32 = words[3].parse().unwrap();
            for entry in lock(&inbox).iter_mut().filter(|(id, _, _)| *id == uid) {
                entry.2 = true;
            }
            format!("{tag} OK\r\n")
        } else if command.starts_with("LOGOUT") {
            write
                .write_all(format!("* BYE\r\n{tag} OK\r\n").as_bytes())
                .await
                .unwrap();
            return;
        } else {
            format!("{tag} OK\r\n")
        };
        write.write_all(reply.as_bytes()).await.unwrap();
    }
}

async fn smtp_session(stream: tokio::net::TcpStream, sent: Arc<Mutex<Vec<String>>>) {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    write.write_all(b"220 ready\r\n").await.unwrap();
    let mut line = String::new();
    while read.read_line(&mut line).await.unwrap_or(0) > 0 {
        let command = line.trim().to_ascii_uppercase();
        line.clear();
        if command == "DATA" {
            write.write_all(b"354 go\r\n").await.unwrap();
            let mut data = Vec::new();
            loop {
                let mut byte = [0u8];
                read.read_exact(&mut byte).await.unwrap();
                data.push(byte[0]);
                if data.ends_with(b"\r\n.\r\n") {
                    break;
                }
            }
            lock(&sent).push(String::from_utf8_lossy(&data).into_owned());
            write.write_all(b"250 queued\r\n").await.unwrap();
        } else if command == "QUIT" {
            write.write_all(b"221 bye\r\n").await.unwrap();
            return;
        } else {
            write.write_all(b"250 ok\r\n").await.unwrap();
        }
    }
}

impl EmailMock {
    pub async fn start(allowed: &[&str]) -> Self {
        let inbox = Arc::new(Mutex::new(Vec::new()));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let imap = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let smtp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = EmailPlatform::with_defaults();
        config.address = "bot@test".into();
        config.imap_host = "127.0.0.1".into();
        config.imap_port = imap.local_addr().unwrap().port();
        config.smtp_host = "127.0.0.1".into();
        config.smtp_port = smtp.local_addr().unwrap().port();
        config.imap_security = "plain".into();
        config.smtp_security = "plain".into();
        config.poll_seconds = 1;
        config.authserv_id = "mx.test".into();
        config.allowed_users = allowed.iter().map(|user| user.to_string()).collect();
        let boxed = Arc::clone(&inbox);
        tokio::spawn(async move {
            while let Ok((stream, _)) = imap.accept().await {
                tokio::spawn(imap_session(stream, Arc::clone(&boxed)));
            }
        });
        let outbox = Arc::clone(&sent);
        tokio::spawn(async move {
            while let Ok((stream, _)) = smtp.accept().await {
                tokio::spawn(smtp_session(stream, Arc::clone(&outbox)));
            }
        });
        Self {
            inbox,
            sent,
            config,
        }
    }

    /// Deliver a mail; `authenticated` adds the receiving server's SPF pass.
    pub fn deliver(&self, from: &str, text: &str, authenticated: bool) {
        let mut inbox = lock(&self.inbox);
        let uid = inbox.len() as u32 + 1;
        let domain = from.rsplit_once('@').map_or("", |(_, domain)| domain);
        let results = if authenticated { "pass" } else { "fail" };
        let raw = format!(
            "Authentication-Results: mx.test; dmarc={results} header.from={domain}\r\nFrom: <{from}>\r\nTo: <bot@test>\r\nSubject: chat\r\nMessage-ID: <{uid}@test>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
        );
        inbox.push((uid, raw, false));
    }
}

#[async_trait]
impl Mock for EmailMock {
    async fn message(&self, user: &str, text: &str) {
        self.deliver(user, text, true);
    }
    async fn press(&self, _: &str, _: &str) {
        panic!("mail has no buttons");
    }
    async fn outbox(&self) -> Vec<Out> {
        lock(&self.sent)
            .iter()
            .map(|raw| {
                let body = raw
                    .split_once("\r\n\r\n")
                    .map_or("", |(_, body)| body)
                    .trim_end_matches("\r\n.\r\n");
                let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
                let text = base64::engine::general_purpose::STANDARD
                    .decode(compact)
                    .unwrap_or_default();
                Out {
                    text: String::from_utf8_lossy(&text).into_owned(),
                    buttons: Vec::new(),
                    edit: false,
                }
            })
            .collect()
    }
    fn platform(&self) -> Arc<dyn Platform> {
        Arc::new(gateway::email::Email::new(
            self.config.clone(),
            String::new(),
        ))
    }
    fn name(&self) -> &'static str {
        "email"
    }
}

// --------------------------------------------------------------------- Rig

/// A gateway on a persistent kernel with the scripted model.
pub struct Rig {
    pub kernel: Arc<AgentKernelImpl>,
    pub gateway: Arc<Gateway>,
    pub recorder: Arc<common::Recorder>,
    pub data: PathBuf,
    pub task: tokio::task::JoinHandle<()>,
    pub dir: tempfile::TempDir,
}

/// Settings letting `member` talk on `platform` besides the owner.
pub fn settings(platform: &str, member: &str) -> GatewayConfig {
    let chat = Some(ChatPlatform {
        enabled: true,
        allowed_users: vec![member.into()],
        api_base: None,
    });
    let mut settings = GatewayConfig {
        edit_interval_ms: 0,
        permission_profile: Some("elevated".into()),
        ..GatewayConfig::default()
    };
    match platform {
        "telegram" => settings.telegram = chat,
        "discord" => settings.discord = chat,
        "slack" => settings.slack = chat,
        _ => {}
    }
    settings
}

pub async fn rig_in(
    dir: tempfile::TempDir,
    platform: Arc<dyn Platform>,
    settings: GatewayConfig,
    script: impl Fn(&common::Call) -> common::Reply + Send + Sync + 'static,
) -> Rig {
    let data = dir.path().join("data");
    let kernel = common::kernel_at(&data);
    let recorder = common::register(&kernel, script);
    let hub = ConversationHub::install(
        &kernel,
        HubConfig {
            default_provider: common::PROVIDER.into(),
            ..HubConfig::default()
        },
    );
    let gateway = Gateway::new(
        Arc::clone(&kernel),
        hub,
        settings,
        common::PROVIDER.into(),
        "standard".into(),
        &data,
        vec![platform],
    );
    let running = Arc::clone(&gateway);
    let task = tokio::spawn(async move { running.run().await });
    Rig {
        kernel,
        gateway,
        recorder,
        data,
        task,
        dir,
    }
}

pub async fn rig(
    platform: Arc<dyn Platform>,
    settings: GatewayConfig,
    script: impl Fn(&common::Call) -> common::Reply + Send + Sync + 'static,
) -> Rig {
    rig_in(tempfile::tempdir().unwrap(), platform, settings, script).await
}

/// Wait until at least `count` outgoing messages match `matches`; returns
/// the last of them.
pub async fn wait(
    mock: &dyn Mock,
    what: &str,
    count: usize,
    matches: impl Fn(&Out) -> bool,
) -> Out {
    for _ in 0..750 {
        let found: Vec<Out> = mock.outbox().await.into_iter().filter(&matches).collect();
        if found.len() >= count {
            return found.last().unwrap().clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "{}: timed out waiting for {what}: {:#?}",
        mock.name(),
        mock.outbox().await
    );
}
