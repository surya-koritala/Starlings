//! The router between chat platforms and conversation threads.
//!
//! Each chat is a thread on the conversation hub, started and driven as the
//! platform's paired owner (a tenant principal `<platform>:<user id>`), so
//! the hub records the owner as the turn's owner. Every answer to a server
//! request is sent as the person who pressed the button or typed the reply,
//! and `conversation::authorize_answer` decides: only the owner's answer is
//! accepted. Nothing an agent can do reaches that path; platforms drop
//! messages from bots, the gateway's own included.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use harness_server::ConversationHub;
use kernel::auth::{Principal, Role};
use kernel::connector::AgentConnector;
use kernel::conversation::{
    ClientCapabilities, ConversationCaller, ConversationHost, ConversationRequest, ServerRequest,
    ServerRequestAnswer, ServerRequestBody, StopReason, TurnItem, TurnMode, TurnOpen,
};
use kernel::{AgentConfig, AgentId, AgentKernelImpl, Priority};
use tokio::sync::mpsc;

use crate::config::GatewayConfig;
use crate::platform::{safe_name, split, Attachment, Button, Inbound, Platform, Sent};
use crate::state::{PairError, State};

/// Chat commands, shown by `/help`.
pub const HELP: &str = "/new  start a new conversation\n/stop  stop the running answer\n/pair <code>  pair this account as the owner\n/help  this list\nApprovals: press a button, or reply approve or deny.";

struct Pending {
    thread: AgentId,
    request_id: String,
    body: ServerRequestBody,
    text: String,
    sent: Option<Sent>,
    /// Typed replies must repeat it where there are no buttons (email).
    token: String,
}

#[derive(Default)]
struct Chat {
    turn: Option<(AgentId, String)>,
    pending: Option<Pending>,
}

/// The gateway: platforms, the hub and the state file.
pub struct Gateway {
    pub(crate) kernel: Arc<AgentKernelImpl>,
    pub(crate) hub: ConversationHub,
    config: GatewayConfig,
    pub(crate) provider: String,
    pub(crate) profile: String,
    state_path: PathBuf,
    pub(crate) spool: PathBuf,
    platforms: BTreeMap<&'static str, Arc<dyn Platform>>,
    chats: Mutex<HashMap<String, Chat>>,
    declined: Mutex<HashSet<String>>,
}

fn caller(platform: &str, user: &str) -> ConversationCaller {
    ConversationCaller {
        principal: Some(Principal {
            user_id: format!("{platform}:{user}"),
            tenant_id: kernel::context::DEFAULT_TENANT.into(),
            role: Role::User,
            credential: None,
        }),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn token() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_uppercase()
}

/// `approve`, `yes`, `deny`, `no` … with an optional token after it.
fn approval_reply(text: &str) -> Option<(bool, Option<String>)> {
    let mut words = text.split_whitespace();
    let decision = match words
        .next()?
        .to_ascii_lowercase()
        .trim_matches(|c: char| !c.is_alphanumeric())
    {
        "approve" | "approved" | "yes" | "y" | "allow" => true,
        "deny" | "denied" | "no" | "n" | "reject" => false,
        _ => return None,
    };
    Some((decision, words.next().map(str::to_ascii_uppercase)))
}

impl Gateway {
    /// A gateway over `platforms`. `data_dir` holds its state file.
    pub fn new(
        kernel: Arc<AgentKernelImpl>,
        hub: ConversationHub,
        config: GatewayConfig,
        provider: String,
        profile: String,
        data_dir: &std::path::Path,
        platforms: Vec<Arc<dyn Platform>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            kernel,
            hub,
            config,
            provider,
            profile,
            state_path: crate::state::path(data_dir),
            spool: data_dir.join("gateway").join("spool"),
            platforms: platforms
                .into_iter()
                .map(|platform| (platform.name(), platform))
                .collect(),
            chats: Mutex::new(HashMap::new()),
            declined: Mutex::new(HashSet::new()),
        })
    }

    fn state(&self) -> State {
        State::load(&self.state_path).unwrap_or_else(|error| {
            tracing::warn!(%error, "gateway state unreadable");
            State::default()
        })
    }

    /// Receive from every platform and handle what arrives, until the
    /// process ends. A platform whose connection drops is reconnected.
    pub async fn run(self: &Arc<Self>) {
        let (sender, mut receiver) = mpsc::channel::<(&'static str, Inbound)>(256);
        for (name, platform) in &self.platforms {
            let (name, platform, sender) = (*name, Arc::clone(platform), sender.clone());
            tokio::spawn(async move {
                let mut pause = Duration::from_secs(1);
                loop {
                    let (forward, mut events) = mpsc::channel(64);
                    let relay = {
                        let sender = sender.clone();
                        tokio::spawn(async move {
                            while let Some(event) = events.recv().await {
                                if sender.send((name, event)).await.is_err() {
                                    break;
                                }
                            }
                        })
                    };
                    let started = Instant::now();
                    if let Err(error) = platform.receive(forward).await {
                        tracing::warn!(platform = name, %error, "connection lost; reconnecting");
                    }
                    let _ = relay.await;
                    pause = if started.elapsed() > Duration::from_secs(60) {
                        Duration::from_secs(1)
                    } else {
                        (pause * 2).min(Duration::from_secs(60))
                    };
                    tokio::time::sleep(pause).await;
                }
            });
        }
        drop(sender);
        while let Some((name, event)) = receiver.recv().await {
            let gateway = Arc::clone(self);
            tokio::spawn(async move { gateway.handle(name, event).await });
        }
    }

    async fn say(&self, platform: &dyn Platform, chat: &str, text: &str) {
        for piece in split(text, platform.max_len()) {
            if let Err(error) = platform.send(chat, &piece, &[]).await {
                tracing::warn!(platform = platform.name(), %error, "send failed");
            }
        }
    }

    /// Handle one event from `platform`.
    pub async fn handle(self: &Arc<Self>, platform: &str, event: Inbound) {
        let Some(platform) = self.platforms.get(platform).cloned() else {
            return;
        };
        match event {
            Inbound::Message {
                chat,
                user,
                text,
                attachments,
            } => self.message(platform, chat, user, text, attachments).await,
            Inbound::Button { chat, user, data } => self.button(platform, chat, user, data).await,
        }
    }

    async fn message(
        self: &Arc<Self>,
        platform: Arc<dyn Platform>,
        chat: String,
        user: String,
        text: String,
        attachments: Vec<Attachment>,
    ) {
        let name = platform.name();
        let key = format!("{name}:{chat}");
        let mut text = text.trim().to_string();
        // `/command@botname argument` in group chats.
        let command = text
            .split_whitespace()
            .next()
            .filter(|word| word.starts_with('/'))
            .map(|word| {
                word.split('@')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            });
        if command.as_deref() == Some("/pair") {
            let code = text
                .split_once(char::is_whitespace)
                .map_or("", |(_, code)| code.trim());
            let result = State::update(&self.state_path, |state| {
                state.redeem(name, &user, code, chrono::Utc::now())
            });
            let reply = match result {
                Ok(Ok(())) => "Paired: you are the owner of this bot. Send a message to start.",
                Ok(Err(PairError::NoCode)) => "No pairing code is waiting. Run `starlings gateway pair` on the machine running the gateway.",
                Ok(Err(PairError::Wrong)) => "That code is not right.",
                Ok(Err(PairError::Locked)) => "Too many wrong codes: pairing is locked for an hour.",
                Err(_) => "Pairing failed: the gateway cannot write its state.",
            };
            return self.say(&*platform, &chat, reply).await;
        }
        let state = self.state();
        let Some(owner) = state.owners.get(name).cloned() else {
            if lock(&self.declined).insert(format!("unpaired:{name}:{user}")) {
                self.say(&*platform, &chat, "This bot is not paired yet. On the machine running it, run `starlings gateway pair` and send `/pair <code>` here.").await;
            }
            return;
        };
        if owner != user && !self.config.allowed_users(name).contains(&user) {
            if lock(&self.declined).insert(format!("denied:{name}:{user}")) {
                self.say(
                    &*platform,
                    &chat,
                    &format!("You are not on this bot's allow-list. Its owner can add your id ({user}) to allowed_users."),
                )
                .await;
            }
            return;
        }
        let voice = self
            .kernel
            .resource_broker
            .drivers()
            .settings()
            .voice
            .clone();
        let spoke = match self.hear(&*platform, &chat, &voice, &attachments).await {
            Some(heard) if text.is_empty() => {
                text = heard;
                true
            }
            Some(heard) => {
                text = format!("{text}\n\n{heard}");
                true
            }
            None => false,
        };
        match command.as_deref().unwrap_or_default() {
            "/help" | "/start" => return self.say(&*platform, &chat, HELP).await,
            "/stop" => {
                let running = lock(&self.chats)
                    .get(&key)
                    .and_then(|chat| chat.turn.clone());
                if let Some((thread, turn)) = running {
                    let _ = self.hub.interrupt_turn(thread, turn).await;
                }
                return self.say(&*platform, &chat, "Stopped.").await;
            }
            "/new" => {
                let busy = lock(&self.chats)
                    .get(&key)
                    .is_some_and(|chat| chat.turn.is_some());
                if busy {
                    return self
                        .say(
                            &*platform,
                            &chat,
                            "An answer is still running; send /stop first.",
                        )
                        .await;
                }
                let _ = State::update(&self.state_path, |state| state.threads.remove(&key));
                return self
                    .say(&*platform, &chat, "New conversation started.")
                    .await;
            }
            _ => {}
        }
        // A waiting request takes the reply.
        let waiting = lock(&self.chats).get(&key).and_then(|chat| {
            chat.pending.as_ref().map(|pending| {
                (
                    matches!(pending.body, ServerRequestBody::UserQuestion { .. }),
                    pending.token.clone(),
                )
            })
        });
        if let Some((question, token)) = waiting {
            let answer = if question {
                Some(ServerRequestAnswer::Answer { text: text.clone() })
            } else {
                match approval_reply(&text) {
                    Some((allow, typed))
                        if platform.buttons() || typed.as_deref() == Some(token.as_str()) =>
                    {
                        Some(if allow {
                            ServerRequestAnswer::Approve
                        } else {
                            ServerRequestAnswer::Deny { reason: None }
                        })
                    }
                    _ => None,
                }
            };
            match answer {
                Some(answer) => {
                    self.answer(&*platform, &chat, &key, &user, None, answer)
                        .await
                }
                None => {
                    let hint = if platform.buttons() {
                        "Approval waiting: press a button, or reply approve or deny.".to_string()
                    } else {
                        format!("Approval waiting: reply `approve {token}` or `deny {token}`.")
                    };
                    self.say(&*platform, &chat, &hint).await;
                }
            }
            return;
        }
        // A running direct turn takes the message as steering.
        let running = lock(&self.chats)
            .get(&key)
            .and_then(|chat| chat.turn.clone());
        if let Some((thread, turn)) = running {
            if !matches!(self.hub.steer_turn(thread, turn, text).await, Ok(true)) {
                self.say(
                    &*platform,
                    &chat,
                    "Still working on the last message; send /stop to interrupt it.",
                )
                .await;
            }
            return;
        }
        let thread = match self.thread_for(name, &chat, &key, &owner).await {
            Ok(thread) => thread,
            Err(error) => {
                return self
                    .say(
                        &*platform,
                        &chat,
                        &format!("Cannot start a conversation: {error}"),
                    )
                    .await
            }
        };
        let input = self.with_attachments(thread, text, attachments);
        let gateway = Arc::clone(self);
        tokio::spawn(async move {
            gateway
                .run_turn(platform, chat, key, thread, owner, (input, spoke))
                .await
        });
    }

    /// The thread of `key`, started as the owner on a new agent the first
    /// time.
    async fn thread_for(
        &self,
        platform: &str,
        chat: &str,
        key: &str,
        owner: &str,
    ) -> Result<AgentId, String> {
        // A chat is not work in a workspace: it keeps the plain system
        // prompt (set again here because a restart builds the executor anew).
        let plain = |thread: AgentId| async move {
            self.kernel
                .use_plain_system_prompt(thread)
                .await
                .map_err(|error| error.to_string())
        };
        if let Some(thread) = self.state().threads.get(key).and_then(|id| id.parse().ok()) {
            plain(thread).await?;
            return Ok(thread);
        }
        let profile = self
            .config
            .permission_profile
            .clone()
            .unwrap_or_else(|| self.profile.clone());
        let agent = self
            .kernel
            .create_agent_full(AgentConfig {
                name: format!("{platform} chat"),
                task: "chat assistant".into(),
                llm_provider: self.provider.clone(),
                permission_profile: profile,
                priority: Priority::default(),
                sandbox_config: None,
            })
            .await
            .map_err(|error| error.to_string())?
            .id;
        ConversationHost::request(
            &self.hub,
            &caller(platform, owner),
            ConversationRequest::ThreadStart {
                agent_id: Some(agent),
                title: Some(format!("{platform} {chat}")),
                provider: None,
                profile: None,
            },
        )
        .await
        .map_err(|error| error.message)?;
        AgentConnector::connect(&*self.kernel.connector, agent, &self.provider)
            .await
            .map_err(|error| error.to_string())?;
        plain(agent).await?;
        State::update(&self.state_path, |state| {
            state.threads.insert(key.to_string(), agent.to_string())
        })?;
        Ok(agent)
    }

    /// The words of the voice messages among `attachments`
    /// (`[voice] voice_messages`), marked as transcribed. A transcription
    /// that fails is said in the chat; the file is still saved.
    async fn hear(
        &self,
        platform: &dyn Platform,
        chat: &str,
        voice: &kernel::drivers::sound::VoiceSettings,
        attachments: &[Attachment],
    ) -> Option<String> {
        use kernel::drivers::sound;
        if !voice.enabled || !voice.voice_messages {
            return None;
        }
        let mut heard = Vec::new();
        for attachment in attachments
            .iter()
            .filter(|attachment| sound::is_audio_name(&attachment.name))
        {
            match sound::transcribe(
                voice,
                &kernel::drivers::DirectHttp,
                &attachment.bytes,
                &attachment.name,
                &sound::TranscribeOptions::default(),
                None,
            )
            .await
            {
                Ok(transcript) if !transcript.text.trim().is_empty() => {
                    heard.push(transcript.text.trim().to_string())
                }
                Ok(_) => {}
                Err(error) => {
                    self.say(
                        platform,
                        chat,
                        &format!("Could not transcribe the voice message: {error}"),
                    )
                    .await
                }
            }
        }
        (!heard.is_empty()).then(|| format!("[Voice message, transcribed] {}", heard.join(" ")))
    }

    /// Speak `text` and send it as audio after the written reply when
    /// `[voice] auto_tts` asks for it.
    async fn speak(
        &self,
        platform: &dyn Platform,
        chat: &str,
        voice: &kernel::drivers::sound::VoiceSettings,
        spoke: bool,
        text: &str,
    ) {
        use kernel::drivers::sound;
        if !sound::speaks_reply(voice, spoke) || text.trim().is_empty() {
            return;
        }
        let spoken = sound::speak(
            voice,
            &kernel::drivers::DirectHttp,
            text,
            &sound::SpeakOptions::default(),
            false,
        )
        .await;
        let sent = match spoken {
            Ok((audio, _)) => {
                platform
                    .send_audio(
                        chat,
                        &Attachment {
                            name: format!("reply.{}", audio.extension()),
                            bytes: audio.bytes,
                        },
                    )
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = sent {
            tracing::warn!(%error, platform = platform.name(), "spoken reply not sent");
        }
    }

    /// Write `attachments` into the thread's workspace and say where they
    /// are in the input.
    fn with_attachments(
        &self,
        thread: AgentId,
        text: String,
        attachments: Vec<Attachment>,
    ) -> String {
        if attachments.is_empty() {
            return text;
        }
        let Some(workspace) = self.kernel.sandbox_manager.workspace_dir_for_agent(thread) else {
            return format!("{text}\n\n[The user sent files, but this conversation has no workspace to keep them in.]");
        };
        let directory = workspace.join("attachments");
        let mut saved = Vec::new();
        for attachment in attachments {
            let name = safe_name(&attachment.name);
            let mut path = directory.join(&name);
            let mut copy = 1;
            while path.exists() {
                path = directory.join(format!("{copy}-{name}"));
                copy += 1;
            }
            let written = std::fs::create_dir_all(&directory)
                .and_then(|()| std::fs::write(&path, &attachment.bytes));
            match written {
                Ok(()) => saved.push(format!(
                    "attachments/{} ({} bytes)",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    attachment.bytes.len()
                )),
                Err(error) => tracing::warn!(%error, "attachment not saved"),
            }
        }
        let text = if text.is_empty() {
            "The user sent files.".to_string()
        } else {
            text
        };
        format!(
            "{text}\n\n[Files the user sent, saved in the workspace: {}]",
            saved.join(", ")
        )
    }

    async fn run_turn(
        self: Arc<Self>,
        platform: Arc<dyn Platform>,
        chat: String,
        key: String,
        thread: AgentId,
        owner: String,
        // The message, and whether the person spoke it (a voice message).
        (input, spoke): (String, bool),
    ) {
        let turn_id = uuid::Uuid::new_v4().to_string();
        lock(&self.chats).entry(key.clone()).or_default().turn = Some((thread, turn_id.clone()));
        let opened = ConversationHost::open_turn(
            &self.hub,
            &caller(platform.name(), &owner),
            TurnOpen::Start {
                thread,
                turn_id,
                input,
                attachments: Vec::new(),
                mode: TurnMode::Direct,
                client: ClientCapabilities {
                    user_questions: true,
                    tool_approvals: true,
                    plan_approvals: false,
                },
                dry_run: false,
            },
        )
        .await;
        let mut frames = match opened {
            Ok(frames) => frames,
            Err(error) => {
                lock(&self.chats).entry(key).or_default().turn = None;
                return self
                    .say(
                        &*platform,
                        &chat,
                        &format!("The agent could not start: {}", error.message),
                    )
                    .await;
            }
        };
        let mut reply = Reply::new(
            Arc::clone(&platform),
            chat.clone(),
            Duration::from_millis(self.config.edit_interval_ms),
        );
        reply.begin().await;
        while let Some(frame) = frames.recv().await {
            match frame.item {
                TurnItem::AgentMessageDelta { delta } => reply.push(&delta).await,
                TurnItem::ToolCallStarted { name, .. } => reply.status(&name).await,
                TurnItem::ServerRequest { request } => {
                    self.ask(&*platform, &chat, &key, thread, request).await
                }
                TurnItem::ServerRequestResolved {
                    request_id,
                    resolution,
                } => {
                    self.resolved(&*platform, &chat, &key, &request_id, &resolution)
                        .await
                }
                TurnItem::TurnCompleted {
                    stop_reason,
                    content,
                    ..
                } => {
                    let answered = !content.trim().is_empty();
                    let text = match stop_reason {
                        _ if answered => content,
                        StopReason::Interrupted => "(stopped)".into(),
                        StopReason::Completed => "(no answer)".into(),
                        other => format!("(the turn ended: {other:?})"),
                    };
                    reply.finish(&text).await;
                    if answered {
                        let voice = self
                            .kernel
                            .resource_broker
                            .drivers()
                            .settings()
                            .voice
                            .clone();
                        self.speak(&*platform, &chat, &voice, spoke, &text).await;
                    }
                    break;
                }
                _ => {}
            }
        }
        let mut chats = lock(&self.chats);
        let entry = chats.entry(key).or_default();
        entry.turn = None;
        entry.pending = None;
    }

    async fn ask(
        &self,
        platform: &dyn Platform,
        chat: &str,
        key: &str,
        thread: AgentId,
        request: ServerRequest,
    ) {
        let token = token();
        let id = &request.request_id;
        let (text, buttons) = match &request.body {
            ServerRequestBody::ToolApproval {
                tool,
                arguments_summary,
                policy,
                origin,
                ..
            } => {
                let who = origin
                    .as_ref()
                    .map_or("The agent".to_string(), |origin| origin.label());
                let text = format!(
                    "Approval needed ({policy}): {who} wants to run {tool} {arguments_summary}\nOnly the owner can answer."
                );
                let buttons = vec![
                    Button {
                        label: "Approve".into(),
                        data: format!("approve:{id}"),
                    },
                    Button {
                        label: "Deny".into(),
                        data: format!("deny:{id}"),
                    },
                ];
                (text, buttons)
            }
            ServerRequestBody::UserQuestion { question, choices } => {
                let mut text = format!("Question: {question}");
                for (index, choice) in choices.iter().enumerate() {
                    text.push_str(&format!("\n{}. {choice}", index + 1));
                }
                text.push_str("\nReply with your answer.");
                let buttons = choices
                    .iter()
                    .enumerate()
                    .take(8)
                    .map(|(index, choice)| Button {
                        label: choice.chars().take(60).collect(),
                        data: format!("answer:{id}:{index}"),
                    })
                    .collect();
                (text, buttons)
            }
            // This client does not take plan approvals; the hub never asks.
            ServerRequestBody::PlanApproval { .. } => return,
        };
        let (text, buttons) = if platform.buttons() {
            (text, buttons)
        } else if matches!(request.body, ServerRequestBody::ToolApproval { .. }) {
            (
                format!("{text}\nReply `approve {token}` or `deny {token}`."),
                Vec::new(),
            )
        } else {
            (text, Vec::new())
        };
        let sent = platform.send(chat, &text, &buttons).await.ok();
        lock(&self.chats)
            .entry(key.to_string())
            .or_default()
            .pending = Some(Pending {
            thread,
            request_id: request.request_id,
            body: request.body,
            text,
            sent,
            token,
        });
    }

    async fn resolved(
        &self,
        platform: &dyn Platform,
        chat: &str,
        key: &str,
        request_id: &str,
        resolution: &str,
    ) {
        let pending = {
            let mut chats = lock(&self.chats);
            let entry = chats.entry(key.to_string()).or_default();
            if entry
                .pending
                .as_ref()
                .is_some_and(|pending| pending.request_id == request_id)
            {
                entry.pending.take()
            } else {
                None
            }
        };
        let Some(pending) = pending else { return };
        let note = format!("{}\n→ {}", pending.text, resolution.replace('_', " "));
        match (&pending.sent, platform.edits()) {
            (Some(sent), true) => {
                let _ = platform.edit(chat, sent, &note, &[]).await;
            }
            _ => {
                self.say(
                    platform,
                    chat,
                    &format!("→ {}", resolution.replace('_', " ")),
                )
                .await
            }
        }
    }

    async fn button(
        self: &Arc<Self>,
        platform: Arc<dyn Platform>,
        chat: String,
        user: String,
        data: String,
    ) {
        let key = format!("{}:{chat}", platform.name());
        let mut parts = data.splitn(3, ':');
        let (action, request_id) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let answer = match action {
            "approve" => ServerRequestAnswer::Approve,
            "deny" => ServerRequestAnswer::Deny { reason: None },
            "answer" => {
                let index: usize = parts
                    .next()
                    .and_then(|index| index.parse().ok())
                    .unwrap_or(usize::MAX);
                let choice = lock(&self.chats)
                    .get(&key)
                    .and_then(|chat| match &chat.pending {
                        Some(Pending {
                            body: ServerRequestBody::UserQuestion { choices, .. },
                            ..
                        }) => choices.get(index).cloned(),
                        _ => None,
                    });
                match choice {
                    Some(text) => ServerRequestAnswer::Answer { text },
                    None => {
                        return self
                            .say(&*platform, &chat, "That question is no longer waiting.")
                            .await
                    }
                }
            }
            _ => return,
        };
        self.answer(&*platform, &chat, &key, &user, Some(request_id), answer)
            .await;
    }

    /// Answer the chat's waiting request as `user`. The hub accepts it only
    /// from the owner (`authorize_answer`).
    async fn answer(
        &self,
        platform: &dyn Platform,
        chat: &str,
        key: &str,
        user: &str,
        request_id: Option<&str>,
        answer: ServerRequestAnswer,
    ) {
        let pending = lock(&self.chats).get(key).and_then(|chat| {
            chat.pending
                .as_ref()
                .map(|pending| (pending.thread, pending.request_id.clone()))
        });
        let Some((thread, waiting)) =
            pending.filter(|(_, waiting)| request_id.is_none_or(|id| id == waiting))
        else {
            return self
                .say(platform, chat, "That request is no longer waiting.")
                .await;
        };
        let result = ConversationHost::request(
            &self.hub,
            &caller(platform.name(), user),
            ConversationRequest::Answer {
                thread,
                request_id: waiting,
                answer,
            },
        )
        .await;
        if let Err(error) = result {
            let text = if error.message.contains("only the user who started the turn") {
                "Only the paired owner can answer this.".to_string()
            } else {
                format!("Not answered: {}", error.message)
            };
            self.say(platform, chat, &text).await;
        }
    }

    /// Send `text` to `target` (`<platform>:<chat>`).
    pub async fn deliver(&self, target: &str, text: &str) -> Result<(), String> {
        let (name, chat) = target
            .split_once(':')
            .ok_or_else(|| format!("'{target}' is not <platform>:<chat>"))?;
        let platform = self
            .platforms
            .get(name)
            .ok_or_else(|| format!("platform '{name}' is not set up"))?;
        for piece in split(text, platform.max_len()) {
            platform.send(chat, &piece, &[]).await?;
        }
        Ok(())
    }

    /// The chat (`<platform>:<chat>`) whose thread is `agent`.
    pub fn chat_of(&self, agent: &str) -> Option<String> {
        self.state()
            .threads
            .into_iter()
            .find(|(_, thread)| thread == agent)
            .map(|(key, _)| key)
    }
}

/// A reply that streams as edits of one message.
struct Reply {
    platform: Arc<dyn Platform>,
    chat: String,
    sent: Option<Sent>,
    text: String,
    shown: String,
    last: Instant,
    interval: Duration,
}

impl Reply {
    fn new(platform: Arc<dyn Platform>, chat: String, interval: Duration) -> Self {
        Self {
            platform,
            chat,
            sent: None,
            text: String::new(),
            shown: String::new(),
            last: Instant::now(),
            interval,
        }
    }

    async fn begin(&mut self) {
        if self.platform.edits() {
            self.sent = self.platform.send(&self.chat, "…", &[]).await.ok();
            self.shown = "…".into();
            self.last = Instant::now();
        }
    }

    async fn show(&mut self, view: String) {
        let Some(sent) = &self.sent else { return };
        if view == self.shown || self.last.elapsed() < self.interval {
            return;
        }
        if self
            .platform
            .edit(&self.chat, sent, &view, &[])
            .await
            .is_ok()
        {
            self.shown = view;
        }
        self.last = Instant::now();
    }

    async fn push(&mut self, delta: &str) {
        self.text.push_str(delta);
        let max = self.platform.max_len().saturating_sub(2);
        let mut view = self.text.clone();
        if view.len() > max {
            let mut start = view.len() - max;
            while !view.is_char_boundary(start) {
                start += 1;
            }
            view = format!("…{}", &view[start..]);
        }
        self.show(format!("{view} …")).await;
    }

    async fn status(&mut self, tool: &str) {
        if self.text.is_empty() {
            self.show(format!("… ({tool})")).await;
        }
    }

    async fn finish(&mut self, text: &str) {
        let mut pieces = split(text, self.platform.max_len()).into_iter();
        let first = pieces.next().unwrap_or_default();
        let edited = match &self.sent {
            Some(sent) => self
                .platform
                .edit(&self.chat, sent, &first, &[])
                .await
                .is_ok(),
            None => false,
        };
        if !edited {
            let _ = self.platform.send(&self.chat, &first, &[]).await;
        }
        for piece in pieces {
            let _ = self.platform.send(&self.chat, &piece, &[]).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_approvals_are_read_strictly() {
        assert_eq!(approval_reply("approve"), Some((true, None)));
        assert_eq!(
            approval_reply("Yes K3J9QX"),
            Some((true, Some("K3J9QX".into())))
        );
        assert_eq!(
            approval_reply("deny k3j9qx"),
            Some((false, Some("K3J9QX".into())))
        );
        assert_eq!(approval_reply("sure"), None);
        assert_eq!(approval_reply(""), None);
    }
}
