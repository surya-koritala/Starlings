//! Several API keys for one provider, used as one provider.
//!
//! Requests go to the first key that is not cooling down, so a prompt cache
//! keyed to the account stays warm. A key that is rate limited cools down
//! for the time the provider asked (or a minute), and the same request is
//! sent at once with the next key; a key the provider rejects, or whose
//! account has no credit, cools down for an hour. When every key is cooling
//! down, the error of the last one tried comes back, with its retry-after.
//!
//! Every key reaches the same endpoint and model under the same provider
//! id, so budgets, receipts and the syscall gate see one provider. A
//! request whose reply already started streaming is never sent again.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_core::future::BoxFuture;
use kernel::connector::*;
use kernel::{ConnectorError, ProviderId};

/// Cool-down of a rate-limited key when the provider gave no retry-after.
pub const DEFAULT_RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(60);
/// Cool-down of a key the provider rejected or whose account has no credit.
pub const REJECTED_KEY_COOLDOWN: Duration = Duration::from_secs(60 * 60);

/// How a pool picks among the keys that are not cooling down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PoolStrategy {
    /// The first key, in the order given, until it is limited.
    #[default]
    FillFirst,
    /// Each request starts with the key after the last one used.
    RoundRobin,
    /// Each request starts with a key picked at random.
    Random,
    /// Each request starts with the key used least so far.
    LeastUsed,
}

impl std::str::FromStr for PoolStrategy {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "" | "fill_first" => Ok(Self::FillFirst),
            "round_robin" => Ok(Self::RoundRobin),
            "random" => Ok(Self::Random),
            "least_used" => Ok(Self::LeastUsed),
            other => Err(format!(
                "invalid pool_strategy '{other}' (expected fill_first, round_robin, random or least_used)"
            )),
        }
    }
}

struct PoolState {
    cooling_until: Mutex<Vec<Option<Instant>>>,
    strategy: PoolStrategy,
    /// Requests started with each key.
    uses: Mutex<Vec<u64>>,
    turn: std::sync::atomic::AtomicUsize,
}

impl PoolState {
    /// Keys to try, in order: those not cooling down by index; when all
    /// are, the one that is free soonest.
    fn order(&self) -> Vec<usize> {
        let now = Instant::now();
        let cooling = self
            .cooling_until
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let free: Vec<usize> = (0..cooling.len())
            .filter(|&index| cooling[index].is_none_or(|until| until <= now))
            .collect();
        if !free.is_empty() {
            return self.arrange(free);
        }
        (0..cooling.len())
            .min_by_key(|&index| cooling[index])
            .into_iter()
            .collect()
    }

    /// The key a question that sends no request goes to: the first one
    /// not cooling down.
    fn peek(&self) -> usize {
        let now = Instant::now();
        let cooling = self
            .cooling_until
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (0..cooling.len())
            .find(|&index| cooling[index].is_none_or(|until| until <= now))
            .unwrap_or(0)
    }

    /// `free` (keys by index) with the strategy's choice first.
    fn arrange(&self, mut free: Vec<usize>) -> Vec<usize> {
        let turn = self.turn.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut uses = self
            .uses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let first = match self.strategy {
            PoolStrategy::FillFirst => 0,
            PoolStrategy::RoundRobin => turn % free.len(),
            PoolStrategy::Random => {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.subsec_nanos() as usize);
                (nanos ^ turn.wrapping_mul(0x9e37_79b9)) % free.len()
            }
            PoolStrategy::LeastUsed => (0..free.len())
                .min_by_key(|&position| uses[free[position]])
                .unwrap_or(0),
        };
        free.rotate_left(first);
        uses[free[0]] += 1;
        free
    }

    fn cool(&self, index: usize, error: &ConnectorError) -> bool {
        let pause = match error {
            ConnectorError::RateLimited(limit) => limit
                .retry_after_ms
                .map_or(DEFAULT_RATE_LIMIT_COOLDOWN, Duration::from_millis),
            ConnectorError::Authentication(_) => REJECTED_KEY_COOLDOWN,
            ConnectorError::Authorization(context)
                if context
                    .message
                    .starts_with("provider account has no credits") =>
            {
                REJECTED_KEY_COOLDOWN
            }
            _ => return false,
        };
        self.cooling_until
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[index] =
            Some(Instant::now() + pause);
        true
    }

    fn cooling(&self) -> usize {
        let now = Instant::now();
        self.cooling_until
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|until| until.is_some_and(|until| until > now))
            .count()
    }
}

/// One provider served with several keys. Each member is the same adapter
/// built with a different key.
pub struct CredentialPool {
    members: Arc<Vec<Arc<dyn LlmProviderAdapter>>>,
    state: Arc<PoolState>,
}

impl CredentialPool {
    /// A pool of `members`, tried in order. Panics on an empty list.
    pub fn new(members: Vec<Arc<dyn LlmProviderAdapter>>) -> Self {
        assert!(!members.is_empty(), "a credential pool needs a key");
        Self {
            state: Arc::new(PoolState {
                cooling_until: Mutex::new(vec![None; members.len()]),
                strategy: PoolStrategy::default(),
                uses: Mutex::new(vec![0; members.len()]),
                turn: std::sync::atomic::AtomicUsize::new(0),
            }),
            members: Arc::new(members),
        }
    }

    /// The same pool picking keys by `strategy`.
    pub fn with_strategy(self, strategy: PoolStrategy) -> Self {
        let keys = self.members.len();
        Self {
            state: Arc::new(PoolState {
                cooling_until: Mutex::new(vec![None; keys]),
                strategy,
                uses: Mutex::new(vec![0; keys]),
                turn: std::sync::atomic::AtomicUsize::new(0),
            }),
            members: self.members,
        }
    }

    /// Number of keys.
    pub fn len(&self) -> usize {
        self.members.len()
    }

    /// Always false: a pool has at least one key.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Number of keys cooling down now.
    pub fn cooling(&self) -> usize {
        self.state.cooling()
    }

    fn first(&self) -> &Arc<dyn LlmProviderAdapter> {
        &self.members[0]
    }
}

#[async_trait::async_trait]
impl LlmProviderAdapter for CredentialPool {
    fn id(&self) -> &ProviderId {
        self.first().id()
    }
    fn name(&self) -> &str {
        self.first().name()
    }
    fn provider_type(&self) -> ProviderType {
        self.first().provider_type()
    }
    async fn is_available(&self) -> bool {
        let index = self.state.peek();
        self.members[index].is_available().await
    }
    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        let index = self.state.peek();
        let head: Arc<dyn LlmSession> = Arc::from(self.members[index].create_session().await?);
        Ok(Box::new(PooledSession {
            members: Arc::clone(&self.members),
            state: Arc::clone(&self.state),
            head,
        }))
    }
    fn max_provider_attempts(&self) -> u32 {
        self.first()
            .max_provider_attempts()
            .saturating_mul(u32::try_from(self.members.len()).unwrap_or(u32::MAX))
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.first().capabilities()
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
        let index = self.state.peek();
        self.members[index].list_models().await
    }
    async fn unavailability_hint(&self) -> Option<String> {
        self.first().unavailability_hint().await
    }
    fn sends_image_attachments(&self) -> bool {
        self.first().sends_image_attachments()
    }
    async fn model_info(&self, model_id: &str) -> ModelInfo {
        self.first().model_info(model_id).await
    }
    fn translate_to_provider(&self, msg: &StandardMessage) -> serde_json::Value {
        self.first().translate_to_provider(msg)
    }
    fn translate_from_provider(&self, value: &serde_json::Value) -> Option<StandardMessage> {
        self.first().translate_from_provider(value)
    }
}

struct PooledSession {
    members: Arc<Vec<Arc<dyn LlmProviderAdapter>>>,
    state: Arc<PoolState>,
    /// Session of the key first in line when this session was made; it
    /// answers the questions that do not send anything.
    head: Arc<dyn LlmSession>,
}

type SendFn<'a> = dyn Fn(Arc<dyn LlmSession>) -> BoxFuture<'a, Result<LlmResponse, ConnectorError>>
    + std::marker::Send
    + Sync
    + 'a;

impl PooledSession {
    /// Send with each key in turn until one answers, a failure is not the
    /// key's, or the reply was already visible to the caller.
    async fn rotate<'a>(
        &'a self,
        visible: Option<&'a ProviderEventSink>,
        send: &SendFn<'a>,
    ) -> Result<LlmResponse, ConnectorError> {
        let mut last = None;
        for index in self.state.order() {
            // A session per key; making one does no I/O.
            let session: Arc<dyn LlmSession> =
                Arc::from(self.members[index].create_session().await?);
            match send(session).await {
                Ok(response) => return Ok(response),
                Err(error) => {
                    if visible.is_some_and(ProviderEventSink::has_emitted)
                        || !self.state.cool(index, &error)
                    {
                        return Err(error);
                    }
                    tracing::warn!(
                        provider = %self.head.provider_id(),
                        key = index + 1,
                        %error,
                        "API key is cooling down; trying the next key"
                    );
                    last = Some(error);
                }
            }
        }
        Err(last.unwrap_or_else(|| {
            ConnectorError::ProviderUnavailable(self.head.provider_id().clone())
        }))
    }
}

#[async_trait::async_trait]
impl LlmSession for PooledSession {
    async fn send(&self, messages: Vec<StandardMessage>) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move { session.send(messages).await })
        })
        .await
    }

    async fn send_with_tools(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move { session.send_with_tools(messages, tools).await })
        })
        .await
    }

    async fn send_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move { session.send_with_options(messages, tools, options).await })
        })
        .await
    }

    async fn send_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move {
                session
                    .send_controlled(messages, tools, options, cancellation)
                    .await
            })
        })
        .await
    }

    async fn send_structured(
        &self,
        messages: Vec<StandardMessage>,
        output: &StructuredOutput,
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move {
                session
                    .send_structured(messages, output, options, cancellation)
                    .await
            })
        })
        .await
    }

    async fn send_streaming(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move { session.send_streaming(messages, tools).await })
        })
        .await
    }

    async fn send_streaming_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move {
                session
                    .send_streaming_with_options(messages, tools, options)
                    .await
            })
        })
        .await
    }

    async fn send_streaming_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(None, &|session| {
            let messages = messages.clone();
            Box::pin(async move {
                session
                    .send_streaming_controlled(messages, tools, options, cancellation)
                    .await
            })
        })
        .await
    }

    async fn send_streaming_events_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: ProviderEventSink,
    ) -> Result<LlmResponse, ConnectorError> {
        self.rotate(Some(&events), &|session| {
            let messages = messages.clone();
            let events = events.clone();
            Box::pin(async move {
                session
                    .send_streaming_events_controlled(
                        messages,
                        tools,
                        options,
                        cancellation,
                        events,
                    )
                    .await
            })
        })
        .await
    }

    fn enforces_max_output_tokens(&self) -> bool {
        self.head.enforces_max_output_tokens()
    }
    fn provider_id(&self) -> &ProviderId {
        self.head.provider_id()
    }
    fn model_id(&self) -> &str {
        self.head.model_id()
    }
    fn estimate_prompt_tokens(&self, messages: &[StandardMessage]) -> Option<u32> {
        self.head.estimate_prompt_tokens(messages)
    }
    fn model_info(&self) -> Option<ModelInfo> {
        self.head.model_info()
    }
    fn offered_tool_definitions(&self, tools: &[ToolDefinition]) -> Option<Vec<ToolDefinition>> {
        self.head.offered_tool_definitions(tools)
    }
    fn tool_prompt_overhead(&self, tools: &[ToolDefinition]) -> u32 {
        self.head.tool_prompt_overhead(tools)
    }
    fn validate_tool_policy(&self, tools: &[ToolDefinition]) -> Result<(), ConnectorError> {
        self.head.validate_tool_policy(tools)
    }
    fn max_provider_attempts(&self) -> u32 {
        self.head
            .max_provider_attempts()
            .saturating_mul(u32::try_from(self.members.len()).unwrap_or(u32::MAX))
    }
}

#[cfg(test)]
mod strategy_tests {
    use super::*;

    #[test]
    fn strategies_choose_the_first_key_of_each_request() {
        let state = |strategy| PoolState {
            cooling_until: Mutex::new(vec![None; 3]),
            strategy,
            uses: Mutex::new(vec![0; 3]),
            turn: std::sync::atomic::AtomicUsize::new(0),
        };
        let fill = state(PoolStrategy::FillFirst);
        assert_eq!(fill.order(), vec![0, 1, 2]);
        assert_eq!(fill.order(), vec![0, 1, 2]);
        let round = state(PoolStrategy::RoundRobin);
        let firsts: Vec<usize> = (0..4).map(|_| round.order()[0]).collect();
        assert_eq!(firsts, vec![0, 1, 2, 0]);
        let least = state(PoolStrategy::LeastUsed);
        let firsts: Vec<usize> = (0..6).map(|_| least.order()[0]).collect();
        assert_eq!(firsts, vec![0, 1, 2, 0, 1, 2]);
        let random = state(PoolStrategy::Random);
        assert_eq!(random.order().len(), 3);
        assert_eq!("round-robin".parse(), Ok(PoolStrategy::RoundRobin));
        assert!("fastest".parse::<PoolStrategy>().is_err());
    }
}
