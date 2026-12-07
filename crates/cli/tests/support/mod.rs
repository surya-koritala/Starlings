//! A scripted, streaming, in-process model and a real kernel with the
//! conversation hub installed. Nothing here touches the network.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use harness_server::{ConversationHub, HubConfig};
use kernel::connector::{
    LlmProviderAdapter, LlmRequestOptions, LlmResponse, LlmSession, LlmUsage, ProviderCapabilities,
    ProviderEventSink, ProviderStreamEvent, ProviderType, StandardMessage, ToolCall,
    ToolDefinition,
};
use kernel::{AgentConfig, AgentKernelImpl, ConnectorError, Priority, ProviderId};
use serde_json::{json, Value};

pub const PROVIDER: &str = "scripted";

/// One model request, as the script sees it.
pub struct Call {
    /// The last user message.
    pub prompt: String,
    /// Tool results since that message, oldest first.
    pub tool_results: Vec<String>,
    /// Every message's role and text, oldest first.
    pub transcript: Vec<(String, String)>,
}

/// What the scripted model does.
#[derive(Clone)]
pub enum Reply {
    /// Text in one piece.
    Text(String),
    /// Text in `chunks`, the first after `first`, the rest `gap` apart.
    Stream {
        first: Duration,
        chunks: Vec<String>,
        gap: Duration,
    },
    /// One tool call.
    Tool(&'static str, Value),
    /// One delta, then wait until the request is cancelled.
    Hold(String),
    /// A reply after a delay.
    After(Duration, Box<Reply>),
}

impl Reply {
    pub fn stream(first_ms: u64, chunks: &[&str], gap_ms: u64) -> Self {
        Self::Stream {
            first: Duration::from_millis(first_ms),
            chunks: chunks.iter().map(|chunk| chunk.to_string()).collect(),
            gap: Duration::from_millis(gap_ms),
        }
    }
}

type Script = dyn Fn(&Call) -> Reply + Send + Sync;

/// What the model saw and when it answered.
#[derive(Default)]
pub struct Recorder {
    /// The last user message of every request.
    pub prompts: Mutex<Vec<String>>,
    /// The whole conversation of every request.
    pub transcripts: Mutex<Vec<Vec<(String, String)>>>,
    /// When each request reached the model.
    pub started: Mutex<Vec<Instant>>,
    /// When each request's first text delta was handed to the kernel.
    pub first_delta: Mutex<Vec<Instant>>,
    /// When every text delta was handed to the kernel.
    pub deltas: Mutex<Vec<Instant>>,
    /// The model id of each request.
    pub models: Mutex<Vec<String>>,
}

struct Adapter {
    id: ProviderId,
    model: String,
    script: Arc<Script>,
    recorder: Arc<Recorder>,
}

struct Session {
    id: ProviderId,
    model: String,
    script: Arc<Script>,
    recorder: Arc<Recorder>,
}

fn usage(content: &str) -> LlmUsage {
    LlmUsage::reported(1_000, (content.len() as u32 / 4).max(1), 0)
}

impl Session {
    fn call(&self, messages: &[StandardMessage]) -> Reply {
        let last_user = messages
            .iter()
            .rposition(|message| message.role == "user")
            .unwrap_or(0);
        let call = Call {
            prompt: messages
                .get(last_user)
                .map(|message| message.content.clone())
                .unwrap_or_default(),
            tool_results: messages[last_user..]
                .iter()
                .filter(|message| message.role == "tool")
                .map(|message| message.content.clone())
                .collect(),
            transcript: messages
                .iter()
                .map(|message| (message.role.clone(), message.content.clone()))
                .collect(),
        };
        self.recorder.started.lock().unwrap().push(Instant::now());
        self.recorder
            .prompts
            .lock()
            .unwrap()
            .push(call.prompt.clone());
        self.recorder
            .transcripts
            .lock()
            .unwrap()
            .push(call.transcript.clone());
        self.recorder
            .models
            .lock()
            .unwrap()
            .push(self.model.clone());
        (self.script)(&call)
    }

    async fn respond(
        &self,
        messages: Vec<StandardMessage>,
        cancellation: Option<&tokio_util::sync::CancellationToken>,
        events: Option<&ProviderEventSink>,
    ) -> Result<LlmResponse, ConnectorError> {
        let mut reply = self.call(&messages);
        while let Reply::After(delay, inner) = reply {
            tokio::time::sleep(delay).await;
            reply = *inner;
        }
        let mut first = true;
        let mut emit = |text: String| {
            let mark = first;
            first = false;
            async move {
                if let Some(events) = events {
                    let now = Instant::now();
                    if mark {
                        self.recorder.first_delta.lock().unwrap().push(now);
                    }
                    self.recorder.deltas.lock().unwrap().push(now);
                    events.emit(ProviderStreamEvent::TextDelta(text)).await;
                }
            }
        };
        let text = |content: String| LlmResponse {
            usage: usage(&content),
            tokens_used: 1_000 + (content.len() as u32 / 4).max(1),
            content,
            finish_reason: Some("stop".into()),
            tool_calls: Vec::new(),
            provider_metadata: None,
        };
        match reply {
            Reply::Text(content) => {
                emit(content.clone()).await;
                Ok(text(content))
            }
            Reply::Stream { first, chunks, gap } => {
                tokio::time::sleep(first).await;
                for (index, chunk) in chunks.iter().enumerate() {
                    if index > 0 && !gap.is_zero() {
                        tokio::time::sleep(gap).await;
                    }
                    emit(chunk.clone()).await;
                }
                Ok(text(chunks.concat()))
            }
            Reply::Tool(name, arguments) => Ok(LlmResponse {
                content: String::new(),
                finish_reason: Some("tool_calls".into()),
                tokens_used: 1_010,
                usage: LlmUsage::reported(1_000, 10, 0),
                tool_calls: vec![ToolCall {
                    id: format!("call_{}", uuid::Uuid::new_v4().simple()),
                    name: name.to_string(),
                    arguments,
                    malformed: None,
                }],
                provider_metadata: None,
            }),
            Reply::After(..) => unreachable!("delays are taken above"),
            Reply::Hold(before) => {
                emit(before).await;
                match cancellation {
                    Some(cancellation) => cancellation.cancelled().await,
                    None => std::future::pending::<()>().await,
                }
                Err(ConnectorError::cancelled(self.id.clone(), None))
            }
        }
    }
}

#[async_trait]
impl LlmSession for Session {
    async fn send(&self, messages: Vec<StandardMessage>) -> Result<LlmResponse, ConnectorError> {
        self.respond(messages, None, None).await
    }

    async fn send_with_tools(
        &self,
        messages: Vec<StandardMessage>,
        _tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.respond(messages, None, None).await
    }

    async fn send_streaming_events_controlled(
        &self,
        messages: Vec<StandardMessage>,
        _tools: &[ToolDefinition],
        _options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: ProviderEventSink,
    ) -> Result<LlmResponse, ConnectorError> {
        self.respond(messages, Some(cancellation), Some(&events))
            .await
    }

    fn enforces_max_output_tokens(&self) -> bool {
        true
    }

    fn provider_id(&self) -> &ProviderId {
        &self.id
    }

    fn model_id(&self) -> &str {
        &self.model
    }
}

#[async_trait]
impl LlmProviderAdapter for Adapter {
    fn id(&self) -> &ProviderId {
        &self.id
    }

    fn name(&self) -> &str {
        "scripted"
    }

    fn provider_type(&self) -> ProviderType {
        ProviderType::Local
    }

    async fn is_available(&self) -> bool {
        true
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(Session {
            id: self.id.clone(),
            model: self.model.clone(),
            script: Arc::clone(&self.script),
            recorder: Arc::clone(&self.recorder),
        }))
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            native_streaming: true,
            tool_calls: true,
            prompt_cancellation: true,
            context_window: Some(200_000),
            ..ProviderCapabilities::default()
        }
    }

    fn translate_to_provider(&self, message: &StandardMessage) -> Value {
        json!({"role": message.role, "content": message.content})
    }

    fn translate_from_provider(&self, value: &Value) -> Option<StandardMessage> {
        Some(StandardMessage::assistant(value.get("content")?.as_str()?))
    }
}

/// Register a scripted model `model` under provider id `provider`.
pub fn register_model(
    kernel: &AgentKernelImpl,
    provider: &str,
    model: &str,
    script: impl Fn(&Call) -> Reply + Send + Sync + 'static,
) -> Arc<Recorder> {
    let recorder = Arc::new(Recorder::default());
    kernel
        .register_provider(Arc::new(Adapter {
            id: provider.into(),
            model: model.into(),
            script: Arc::new(script),
            recorder: Arc::clone(&recorder),
        }))
        .unwrap();
    recorder
}

/// A kernel on `data_dir` with the rate limits lifted.
pub fn kernel_at(data_dir: &Path) -> Arc<AgentKernelImpl> {
    let mut config = kernel::config::Config {
        data_dir: data_dir.to_path_buf(),
        ..kernel::config::Config::default()
    };
    config.budgets.agent_tokens_per_min = 0;
    config.budgets.tpm = 1_000_000_000;
    config.budgets.rpm = 1_000_000;
    config.budgets.max_concurrent = 8;
    Arc::new(AgentKernelImpl::from_config(&config).unwrap())
}

/// A kernel, the hub, an agent working in a workspace directory, and what
/// the scripted model saw.
pub struct Rig {
    pub kernel: Arc<AgentKernelImpl>,
    pub hub: ConversationHub,
    pub agent: kernel::AgentId,
    pub recorder: Arc<Recorder>,
    pub workspace: PathBuf,
    pub data_dir: PathBuf,
    _dir: tempfile::TempDir,
}

impl Rig {
    pub async fn new(script: impl Fn(&Call) -> Reply + Send + Sync + 'static) -> Self {
        Self::with_profile("standard", script).await
    }

    pub async fn with_profile(
        profile: &str,
        script: impl Fn(&Call) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&workspace).unwrap();
        let kernel = kernel_at(&data_dir);
        let recorder = register_model(&kernel, PROVIDER, "scripted-model", script);
        let hub = ConversationHub::install(
            &kernel,
            HubConfig {
                default_provider: PROVIDER.into(),
                ..HubConfig::default()
            },
        );
        let agent = new_agent(&kernel, &workspace, profile).await;
        hub.start_thread(Some(agent), Some("cli-agent".into()))
            .await
            .unwrap();
        Self {
            kernel,
            hub,
            agent,
            recorder,
            workspace,
            data_dir,
            _dir: dir,
        }
    }
}

/// A CLI agent on `workspace`, as `starlings` creates one.
pub async fn new_agent(
    kernel: &AgentKernelImpl,
    workspace: &Path,
    profile: &str,
) -> kernel::AgentId {
    kernel
        .create_agent_full(AgentConfig {
            name: "cli-agent".into(),
            task: "interactive assistant".into(),
            llm_provider: PROVIDER.into(),
            permission_profile: profile.into(),
            priority: Priority::default(),
            sandbox_config: Some(kernel::SandboxConfig {
                workspace_dir: workspace.to_path_buf(),
                allowed_network_hosts: Some(Vec::new()),
                max_disk_usage_bytes: Some(100 * 1024 * 1024),
                max_memory_bytes: Some(256 * 1024 * 1024),
                isolation_level: kernel::IsolationLevel::Filesystem,
                container_image: None,
            }),
        })
        .await
        .unwrap()
        .id
}
