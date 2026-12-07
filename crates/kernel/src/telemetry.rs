//! Stable, bounded-cardinality request telemetry.
//!
//! Request correlation belongs in traces and logs, never in metric labels.
//! This module deliberately exposes only a fixed subsystem and outcome matrix,
//! making the Prometheus series count independent of tenants, agents, request
//! IDs, tools, providers, paths, URLs, or prompt contents.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Version of the public metric-name, label, type, and unit contract.
pub const TELEMETRY_CONTRACT_VERSION: u32 = 2;

const SUBSYSTEM_COUNT: usize = 12;
const OUTCOME_COUNT: usize = 5;
/// Fixed latency histogram boundaries in microseconds.
pub const REQUEST_DURATION_BUCKETS_MICROSECONDS: [u64; 13] = [
    5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000, 1_000_000, 2_500_000, 5_000_000,
    10_000_000, 30_000_000, 60_000_000,
];
const BUCKET_COUNT: usize = REQUEST_DURATION_BUCKETS_MICROSECONDS.len();

/// Fixed request subsystems allowed as the `subsystem` metric label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum RequestSubsystem {
    Agent = 0,
    Auth = 1,
    Checkpoint = 2,
    Cluster = 3,
    Memory = 4,
    Operator = 5,
    Package = 6,
    Protocol = 7,
    Service = 8,
    Storage = 9,
    System = 10,
    Tool = 11,
}

impl RequestSubsystem {
    pub const ALL: [Self; SUBSYSTEM_COUNT] = [
        Self::Agent,
        Self::Auth,
        Self::Checkpoint,
        Self::Cluster,
        Self::Memory,
        Self::Operator,
        Self::Package,
        Self::Protocol,
        Self::Service,
        Self::Storage,
        Self::System,
        Self::Tool,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Auth => "auth",
            Self::Checkpoint => "checkpoint",
            Self::Cluster => "cluster",
            Self::Memory => "memory",
            Self::Operator => "operator",
            Self::Package => "package",
            Self::Protocol => "protocol",
            Self::Service => "service",
            Self::Storage => "storage",
            Self::System => "system",
            Self::Tool => "tool",
        }
    }

    /// The release-SLO latency class. Agent turns, their checkpoints, memory
    /// (which may wait on an embedding model) and tool calls wait on models or
    /// tools; every other subsystem is the control plane.
    pub const fn class(self) -> RequestClass {
        match self {
            Self::Agent | Self::Checkpoint | Self::Memory | Self::Tool => RequestClass::Agent,
            Self::Auth
            | Self::Cluster
            | Self::Operator
            | Self::Package
            | Self::Protocol
            | Self::Service
            | Self::Storage
            | Self::System => RequestClass::Control,
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|subsystem| subsystem.as_str() == label)
    }

    /// Collapse the static authorization action into a bounded public label.
    pub fn from_action(action: &str) -> Self {
        if action == "agent.call_tool" {
            return Self::Tool;
        }
        match action.split_once('.').map_or(action, |(prefix, _)| prefix) {
            "agent" => Self::Agent,
            "auth" => Self::Auth,
            "checkpoint" => Self::Checkpoint,
            "cluster" => Self::Cluster,
            "context" | "memory" | "snapshot" => Self::Memory,
            "operator" => Self::Operator,
            "package" => Self::Package,
            "protocol" => Self::Protocol,
            "service" => Self::Service,
            "storage" => Self::Storage,
            "tool" => Self::Tool,
            // Node and other privileged kernel operations are intentionally
            // grouped into one stable system series.
            _ => Self::System,
        }
    }
}

/// Latency class allowed as the `class` metric label; see
/// [`RequestSubsystem::class`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestClass {
    Control,
    Agent,
}

impl RequestClass {
    pub const ALL: [Self; 2] = [Self::Control, Self::Agent];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Agent => "agent",
        }
    }
}

/// Fixed request outcomes allowed as the `outcome` metric label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum RequestOutcome {
    Success = 0,
    Rejected = 1,
    Failed = 2,
    TimedOut = 3,
    Cancelled = 4,
}

impl RequestOutcome {
    pub const ALL: [Self; OUTCOME_COUNT] = [
        Self::Success,
        Self::Rejected,
        Self::Failed,
        Self::TimedOut,
        Self::Cancelled,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One stable subsystem/outcome cell in a request telemetry snapshot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RequestTelemetrySample {
    pub subsystem: String,
    pub outcome: String,
    pub requests: u64,
    pub duration_microseconds_total: u64,
    /// Cumulative counts matching
    /// [`REQUEST_DURATION_BUCKETS_MICROSECONDS`].
    pub duration_bucket_counts: Vec<u64>,
}

/// Serializable process-local request telemetry.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RequestTelemetrySnapshot {
    pub in_flight: u64,
    pub samples: Vec<RequestTelemetrySample>,
}

/// Process-local request counters owned by one kernel instance.
pub(crate) struct RequestTelemetry {
    in_flight: AtomicU64,
    requests: [[AtomicU64; OUTCOME_COUNT]; SUBSYSTEM_COUNT],
    duration_microseconds_total: [[AtomicU64; OUTCOME_COUNT]; SUBSYSTEM_COUNT],
    duration_buckets: [[[AtomicU64; BUCKET_COUNT]; OUTCOME_COUNT]; SUBSYSTEM_COUNT],
}

impl Default for RequestTelemetry {
    fn default() -> Self {
        Self {
            in_flight: AtomicU64::new(0),
            requests: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0))),
            duration_microseconds_total: std::array::from_fn(|_| {
                std::array::from_fn(|_| AtomicU64::new(0))
            }),
            duration_buckets: std::array::from_fn(|_| {
                std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0)))
            }),
        }
    }
}

impl RequestTelemetry {
    pub(crate) fn start(&self, subsystem: RequestSubsystem) -> RequestObservation<'_> {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        RequestObservation {
            telemetry: self,
            subsystem,
            started: Instant::now(),
            outcome: None,
        }
    }

    pub(crate) fn snapshot(&self) -> RequestTelemetrySnapshot {
        let mut samples = Vec::with_capacity(SUBSYSTEM_COUNT * OUTCOME_COUNT);
        for subsystem in RequestSubsystem::ALL {
            for outcome in RequestOutcome::ALL {
                samples.push(RequestTelemetrySample {
                    subsystem: subsystem.as_str().to_string(),
                    outcome: outcome.as_str().to_string(),
                    requests: self.requests[subsystem as usize][outcome as usize]
                        .load(Ordering::Relaxed),
                    duration_microseconds_total: self.duration_microseconds_total
                        [subsystem as usize][outcome as usize]
                        .load(Ordering::Relaxed),
                    duration_bucket_counts: self.duration_buckets[subsystem as usize]
                        [outcome as usize]
                        .iter()
                        .map(|bucket| bucket.load(Ordering::Relaxed))
                        .collect(),
                });
            }
        }
        RequestTelemetrySnapshot {
            in_flight: self.in_flight.load(Ordering::Relaxed),
            samples,
        }
    }
}

/// Drop-safe observation. A cancelled dispatch future is still accounted.
pub(crate) struct RequestObservation<'a> {
    telemetry: &'a RequestTelemetry,
    subsystem: RequestSubsystem,
    started: Instant,
    outcome: Option<RequestOutcome>,
}

impl RequestObservation<'_> {
    pub(crate) fn finish(&mut self, outcome: RequestOutcome) {
        self.outcome = Some(outcome);
    }
}

impl Drop for RequestObservation<'_> {
    fn drop(&mut self) {
        let outcome = self.outcome.unwrap_or(RequestOutcome::Cancelled);
        let micros = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.telemetry.requests[self.subsystem as usize][outcome as usize]
            .fetch_add(1, Ordering::Relaxed);
        let _ = self.telemetry.duration_microseconds_total[self.subsystem as usize]
            [outcome as usize]
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                Some(current.saturating_add(micros))
            });
        for (index, boundary) in REQUEST_DURATION_BUCKETS_MICROSECONDS.iter().enumerate() {
            if micros <= *boundary {
                self.telemetry.duration_buckets[self.subsystem as usize][outcome as usize][index]
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
        self.telemetry.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Outcome counts of provider calls, checkpoint recoveries or similar
/// bounded operations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OutcomeCounts {
    pub success: u64,
    pub failed: u64,
    pub timed_out: u64,
    pub cancelled: u64,
}

/// Outcome of one provider call that reached a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderCallOutcome {
    Success,
    Failed,
    TimedOut,
    Cancelled,
}

/// Provider calls by outcome. Quota and policy refusals never reach a
/// provider and are counted by the quota-denial counters instead.
#[derive(Debug, Default)]
pub(crate) struct ProviderCallTelemetry {
    success: AtomicU64,
    failed: AtomicU64,
    timed_out: AtomicU64,
    cancelled: AtomicU64,
}

impl ProviderCallTelemetry {
    pub(crate) fn start(&self) -> ProviderCallObservation<'_> {
        ProviderCallObservation {
            telemetry: self,
            invoked: false,
            outcome: None,
        }
    }

    pub(crate) fn snapshot(&self) -> OutcomeCounts {
        OutcomeCounts {
            success: self.success.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
            timed_out: self.timed_out.load(Ordering::Relaxed),
            cancelled: self.cancelled.load(Ordering::Relaxed),
        }
    }
}

/// Drop-safe provider-call observation. Nothing is counted unless the call
/// was handed to a provider; a dropped invoked call counts as cancelled.
pub(crate) struct ProviderCallObservation<'a> {
    telemetry: &'a ProviderCallTelemetry,
    invoked: bool,
    outcome: Option<ProviderCallOutcome>,
}

impl ProviderCallObservation<'_> {
    pub(crate) fn invoked(&mut self) {
        self.invoked = true;
    }

    pub(crate) fn finish(&mut self, outcome: ProviderCallOutcome) {
        self.outcome = Some(outcome);
    }
}

impl Drop for ProviderCallObservation<'_> {
    fn drop(&mut self) {
        if !self.invoked {
            return;
        }
        let counter = match self.outcome.unwrap_or(ProviderCallOutcome::Cancelled) {
            ProviderCallOutcome::Success => &self.telemetry.success,
            ProviderCallOutcome::Failed => &self.telemetry.failed,
            ProviderCallOutcome::TimedOut => &self.telemetry.timed_out,
            ProviderCallOutcome::Cancelled => &self.telemetry.cancelled,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

/// How one checkpoint recovery attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointRecoveryOutcome {
    /// The checkpoint was restored and the resumed turn produced a result.
    Recovered,
    /// The kernel refused before restoring any state, leaving the checkpoint
    /// intact or quarantined.
    SafeRejected,
    /// Anything else, including a dropped attempt.
    Failed,
}

/// Checkpoint recovery attempts. Each attempt ends in exactly one outcome,
/// so `recovered + safe_rejected + failed` is the attempt count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CheckpointRecoverySnapshot {
    pub recovered: u64,
    pub safe_rejected: u64,
    pub failed: u64,
    /// Attempts to resume a checkpoint owned by another tenant.
    pub cross_tenant_attempts: u64,
    /// Those of them that were recovered.
    pub cross_tenant_recoveries: u64,
}

impl CheckpointRecoverySnapshot {
    pub fn attempted(&self) -> u64 {
        self.recovered
            .saturating_add(self.safe_rejected)
            .saturating_add(self.failed)
    }
}

#[derive(Debug, Default)]
pub(crate) struct CheckpointRecoveryTelemetry {
    recovered: AtomicU64,
    safe_rejected: AtomicU64,
    failed: AtomicU64,
    cross_tenant_attempts: AtomicU64,
    cross_tenant_recoveries: AtomicU64,
}

impl CheckpointRecoveryTelemetry {
    pub(crate) fn start(&self, cross_tenant: bool) -> CheckpointRecoveryObservation<'_> {
        if cross_tenant {
            self.cross_tenant_attempts.fetch_add(1, Ordering::Relaxed);
        }
        CheckpointRecoveryObservation {
            telemetry: self,
            cross_tenant,
            outcome: None,
        }
    }

    pub(crate) fn snapshot(&self) -> CheckpointRecoverySnapshot {
        CheckpointRecoverySnapshot {
            recovered: self.recovered.load(Ordering::Relaxed),
            safe_rejected: self.safe_rejected.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
            cross_tenant_attempts: self.cross_tenant_attempts.load(Ordering::Relaxed),
            cross_tenant_recoveries: self.cross_tenant_recoveries.load(Ordering::Relaxed),
        }
    }
}

/// Drop-safe recovery attempt; an unfinished attempt counts as failed. The
/// first recorded outcome wins.
pub(crate) struct CheckpointRecoveryObservation<'a> {
    telemetry: &'a CheckpointRecoveryTelemetry,
    cross_tenant: bool,
    outcome: Option<CheckpointRecoveryOutcome>,
}

impl CheckpointRecoveryObservation<'_> {
    pub(crate) fn finish(&mut self, outcome: CheckpointRecoveryOutcome) {
        self.outcome.get_or_insert(outcome);
    }
}

impl Drop for CheckpointRecoveryObservation<'_> {
    fn drop(&mut self) {
        let outcome = self.outcome.unwrap_or(CheckpointRecoveryOutcome::Failed);
        let counter = match outcome {
            CheckpointRecoveryOutcome::Recovered => &self.telemetry.recovered,
            CheckpointRecoveryOutcome::SafeRejected => &self.telemetry.safe_rejected,
            CheckpointRecoveryOutcome::Failed => &self.telemetry.failed,
        };
        counter.fetch_add(1, Ordering::Relaxed);
        if self.cross_tenant && outcome == CheckpointRecoveryOutcome::Recovered {
            self.telemetry
                .cross_tenant_recoveries
                .fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Monotonic quota-ledger health time, accumulated by the runtime's health
/// poll. An interval counts as healthy only when both of its ends were.
#[derive(Debug, Default)]
pub(crate) struct LedgerHealthTelemetry {
    last: std::sync::Mutex<Option<(Instant, bool)>>,
    healthy_ms: AtomicU64,
    unhealthy_ms: AtomicU64,
}

impl LedgerHealthTelemetry {
    pub(crate) fn observe(&self, healthy: bool, now: Instant) {
        let mut last = self.last.lock().unwrap_or_else(|error| error.into_inner());
        if let Some((previous, was_healthy)) = *last {
            let elapsed = u64::try_from(now.saturating_duration_since(previous).as_millis())
                .unwrap_or(u64::MAX);
            let counter = if healthy && was_healthy {
                &self.healthy_ms
            } else {
                &self.unhealthy_ms
            };
            let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                Some(current.saturating_add(elapsed))
            });
        }
        *last = Some((now, healthy));
    }

    /// Healthy and unhealthy milliseconds.
    pub(crate) fn milliseconds(&self) -> (u64, u64) {
        (
            self.healthy_ms.load(Ordering::Relaxed),
            self.unhealthy_ms.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_mapping_is_bounded() {
        assert_eq!(
            RequestSubsystem::from_action("agent.send_message"),
            RequestSubsystem::Agent
        );
        assert_eq!(
            RequestSubsystem::from_action("memory.store"),
            RequestSubsystem::Memory
        );
        assert_eq!(
            RequestSubsystem::from_action("snapshot.restore"),
            RequestSubsystem::Memory
        );
        assert_eq!(
            RequestSubsystem::from_action("agent.call_tool"),
            RequestSubsystem::Tool
        );
        assert_eq!(
            RequestSubsystem::from_action("unknown.dynamic.value"),
            RequestSubsystem::System
        );
    }

    #[test]
    fn completed_and_cancelled_observations_are_accounted() {
        let telemetry = RequestTelemetry::default();
        {
            let mut observation = telemetry.start(RequestSubsystem::Agent);
            observation.finish(RequestOutcome::Success);
        }
        {
            let _cancelled = telemetry.start(RequestSubsystem::Tool);
        }

        let snapshot = telemetry.snapshot();
        assert_eq!(snapshot.in_flight, 0);
        assert_eq!(snapshot.samples.len(), SUBSYSTEM_COUNT * OUTCOME_COUNT);
        assert_eq!(
            snapshot
                .samples
                .iter()
                .find(|sample| sample.subsystem == "agent" && sample.outcome == "success")
                .unwrap()
                .requests,
            1
        );
        assert_eq!(
            snapshot
                .samples
                .iter()
                .find(|sample| sample.subsystem == "tool" && sample.outcome == "cancelled")
                .unwrap()
                .requests,
            1
        );
    }

    #[test]
    fn provider_calls_count_only_once_handed_to_a_provider() {
        let telemetry = ProviderCallTelemetry::default();
        drop(telemetry.start());
        {
            let mut call = telemetry.start();
            call.invoked();
        }
        {
            let mut call = telemetry.start();
            call.invoked();
            call.finish(ProviderCallOutcome::TimedOut);
        }
        assert_eq!(
            telemetry.snapshot(),
            OutcomeCounts {
                success: 0,
                failed: 0,
                timed_out: 1,
                cancelled: 1,
            }
        );
    }

    #[test]
    fn every_checkpoint_recovery_attempt_ends_in_one_outcome() {
        let telemetry = CheckpointRecoveryTelemetry::default();
        {
            let mut attempt = telemetry.start(false);
            attempt.finish(CheckpointRecoveryOutcome::SafeRejected);
            attempt.finish(CheckpointRecoveryOutcome::Recovered);
        }
        telemetry
            .start(true)
            .finish(CheckpointRecoveryOutcome::Recovered);
        drop(telemetry.start(true));
        let snapshot = telemetry.snapshot();
        assert_eq!(
            (snapshot.recovered, snapshot.safe_rejected, snapshot.failed),
            (1, 1, 1)
        );
        assert_eq!(snapshot.attempted(), 3);
        assert_eq!(snapshot.cross_tenant_attempts, 2);
        assert_eq!(snapshot.cross_tenant_recoveries, 1);
    }

    #[test]
    fn ledger_intervals_are_healthy_only_when_both_ends_are() {
        let telemetry = LedgerHealthTelemetry::default();
        let start = Instant::now();
        let at = |millis| start + std::time::Duration::from_millis(millis);
        telemetry.observe(true, at(0));
        telemetry.observe(true, at(1_000));
        telemetry.observe(false, at(1_500));
        telemetry.observe(true, at(2_500));
        telemetry.observe(true, at(3_000));
        assert_eq!(telemetry.milliseconds(), (1_500, 1_500));
    }
}
