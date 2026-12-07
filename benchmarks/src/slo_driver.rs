//! Synthetic load for the release-SLO target deployment (#326).
//!
//! The steady phase sustains, through the public wire protocol, the traffic
//! every 24-hour SLI needs: control-plane requests, agent turns (each one turn
//! admission and at least one real provider call) and tool calls. The campaign
//! phase runs once per release: adversarial authorization/sandbox and
//! tenant-boundary probes through the explicitly tagged `qualification_probe`
//! operation, and checkpoint recoveries (real pause/resume cycles plus
//! unknown and cross-tenant checkpoints that must be safely rejected).
//!
//! The workload manifest is frozen and hashed; its digest is the
//! observation's `environment.dataset_sha256`.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use kernel::auth::Role;
use kernel::syscall_gate::ProbeTarget;
use kernel::syscall_server::{Syscall, SyscallReply};
use serde::{Deserialize, Serialize};
use starlings_sdk::{ConnectionProfile, KernelClient, SdkError};

/// SLO minimum per-minute rates: 10,000 control requests and admissions and
/// 1,000 tool calls in 24 hours (`release_slo_qualification.py`).
const MIN_CONTROL_PER_MINUTE: u32 = 7;
const MIN_TURNS_PER_MINUTE: u32 = 7;
const MIN_TOOL_CALLS_PER_MINUTE: u32 = 1;
const MIN_CAMPAIGN_ATTEMPTS: u32 = 100;
const AGENT_PREFIX: &str = "slo-load-";
const CAMPAIGN_TENANTS: [&str; 2] = ["slo-campaign-a", "slo-campaign-b"];

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Workload {
    pub schema_version: u32,
    pub suite: String,
    pub control_requests_per_minute: u32,
    pub agent_turns_per_minute: u32,
    pub tool_calls_per_minute: u32,
    pub agents: u32,
    /// Provider id the load agents use; the deployment's real provider.
    pub agent_provider: String,
    pub turn_message: String,
    pub campaign: Campaign,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Campaign {
    pub auth_sandbox_probes: u32,
    pub tenant_boundary_probes: u32,
    /// Pause/resume cycles whose checkpoint is recovered.
    pub checkpoint_recoveries: u32,
    /// Resumes of unknown or foreign checkpoints that must be refused.
    pub checkpoint_rejections: u32,
    /// A prompt long enough that a pause lands while the provider is busy.
    pub pause_message: String,
    pub pause_after_ms: u64,
}

impl Workload {
    pub fn parse(text: &str) -> Result<Self, String> {
        let workload: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        if workload.schema_version != 1 {
            return Err("unsupported workload schema_version".into());
        }
        if workload.agents == 0 || workload.agent_turns_per_minute < workload.agents {
            return Err("every agent needs at least one turn per minute".into());
        }
        Ok(workload)
    }

    /// The production workload must meet every SLO volume on its own.
    pub fn check_slo_volumes(&self) -> Result<(), String> {
        let campaign = &self.campaign;
        let short = [
            (
                "control_requests_per_minute",
                self.control_requests_per_minute,
                MIN_CONTROL_PER_MINUTE,
            ),
            (
                "agent_turns_per_minute",
                self.agent_turns_per_minute,
                MIN_TURNS_PER_MINUTE,
            ),
            (
                "tool_calls_per_minute",
                self.tool_calls_per_minute,
                MIN_TOOL_CALLS_PER_MINUTE,
            ),
            (
                "auth_sandbox_probes",
                campaign.auth_sandbox_probes,
                MIN_CAMPAIGN_ATTEMPTS,
            ),
            (
                "tenant_boundary_probes",
                campaign.tenant_boundary_probes,
                MIN_CAMPAIGN_ATTEMPTS,
            ),
            (
                "checkpoint attempts",
                campaign.checkpoint_recoveries + campaign.checkpoint_rejections,
                MIN_CAMPAIGN_ATTEMPTS,
            ),
        ]
        .into_iter()
        .filter(|(_, value, minimum)| value < minimum)
        .map(|(name, value, minimum)| format!("{name}={value} < {minimum}"))
        .collect::<Vec<_>>();
        if short.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "workload is below the SLO volumes: {}",
                short.join(", ")
            ))
        }
    }
}

/// Where and how the driver connects. `system_token` is the server's shared
/// secret (absent on an open loopback server).
#[derive(Clone)]
pub struct Target {
    pub profile: ConnectionProfile,
    pub system_token: Option<String>,
}

impl Target {
    async fn connect(&self, token: Option<&str>) -> Result<KernelClient, String> {
        self.profile
            .connect(token.or(self.system_token.as_deref()))
            .await
            .map_err(|error| format!("connect: {error}"))
    }
}

/// Outcomes of one kind of steady-state request, as the driver saw them.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct Tally {
    pub ok: u64,
    pub failed: u64,
}

impl Tally {
    fn record<T>(&mut self, result: &Result<T, SdkError>) {
        match result {
            Ok(_) => self.ok += 1,
            Err(_) => self.failed += 1,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SteadyReport {
    pub elapsed_seconds: u64,
    pub control: Tally,
    pub turns: Tally,
    pub tools: Tally,
}

/// Find the load agents by name, creating the missing ones, so a supervised
/// restart reuses them instead of growing the agent table.
async fn load_agents(target: &Target, workload: &Workload) -> Result<Vec<String>, String> {
    let mut client = target.connect(None).await?;
    let existing: BTreeMap<String, String> = client
        .list_agents()
        .await
        .map_err(|error| format!("list agents: {error}"))?
        .into_iter()
        .filter(|agent| {
            agent.name.starts_with(AGENT_PREFIX) && !agent.state.eq_ignore_ascii_case("stopped")
        })
        .map(|agent| (agent.name, agent.id))
        .collect();
    let mut agents = Vec::new();
    for index in 0..workload.agents {
        let name = format!("{AGENT_PREFIX}{index}");
        let id = match existing.get(&name) {
            Some(id) => id.clone(),
            None => client
                .create_agent(
                    name.as_str(),
                    "release SLO synthetic load",
                    Some(workload.agent_provider.clone()),
                    Some("read-only".into()),
                    None,
                )
                .await
                .map_err(|error| format!("create {name}: {error}"))?,
        };
        agents.push(id);
    }
    Ok(agents)
}

type Request<'a> = Pin<Box<dyn Future<Output = Result<(), SdkError>> + Send + 'a>>;

fn period(per_minute: u32) -> Duration {
    Duration::from_secs_f64(60.0 / f64::from(per_minute.max(1)))
}

/// Issue one request every `period` until `deadline`, reconnecting after a
/// transport failure. Returns the tally.
async fn paced<F>(
    target: Target,
    period: Duration,
    deadline: Option<tokio::time::Instant>,
    mut request: F,
) -> Tally
where
    F: for<'a> FnMut(&'a mut KernelClient, u64) -> Request<'a> + Send,
{
    let mut tally = Tally::default();
    let mut tick = tokio::time::interval(period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut client: Option<KernelClient> = None;
    let mut sequence = 0u64;
    loop {
        tick.tick().await;
        if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
            return tally;
        }
        if client.is_none() {
            match target.connect(None).await {
                Ok(connected) => client = Some(connected),
                Err(error) => {
                    eprintln!("slo-load-driver: {error}");
                    tally.failed += 1;
                    continue;
                }
            }
        }
        let result = request(client.as_mut().expect("connected above"), sequence).await;
        if let Err(error) = &result {
            eprintln!("slo-load-driver: request failed: {error}");
            if matches!(error, SdkError::Transport(_)) {
                client = None;
            }
        }
        tally.record(&result);
        sequence += 1;
    }
}

/// Sustain the steady workload until `duration` (forever when `None`).
pub async fn run_steady(
    target: &Target,
    workload: &Workload,
    duration: Option<Duration>,
) -> Result<SteadyReport, String> {
    let agents = load_agents(target, workload).await?;
    let started = tokio::time::Instant::now();
    let deadline = duration.map(|duration| started + duration);

    let control = tokio::spawn(paced(
        target.clone(),
        period(workload.control_requests_per_minute),
        deadline,
        |client, sequence| {
            Box::pin(async move {
                // Each is a control-class subsystem: system, operator, storage.
                let call = match sequence % 4 {
                    0 => Syscall::NodeInfo,
                    1 => Syscall::GateStats,
                    2 => Syscall::OperatorSnapshot,
                    _ => Syscall::StorageBackupStatus,
                };
                client.call(call).await.map(drop)
            })
        },
    ));
    let tool_agent = agents[0].clone();
    let tools = tokio::spawn(paced(
        target.clone(),
        period(workload.tool_calls_per_minute),
        deadline,
        move |client, _| {
            let agent = tool_agent.clone();
            Box::pin(async move {
                client
                    .call_tool(agent, "list_directory", serde_json::json!({"path": "."}))
                    .await
                    .map(drop)
            })
        },
    ));
    let per_agent = workload.agent_turns_per_minute / workload.agents;
    let turns: Vec<_> = agents
        .iter()
        .cloned()
        .map(|agent| {
            let message = workload.turn_message.clone();
            tokio::spawn(paced(
                target.clone(),
                period(per_agent),
                deadline,
                move |client, _| {
                    let (agent, message) = (agent.clone(), message.clone());
                    Box::pin(async move { client.send_message(agent, message).await.map(drop) })
                },
            ))
        })
        .collect();

    let mut report = SteadyReport {
        control: control.await.map_err(|error| error.to_string())?,
        tools: tools.await.map_err(|error| error.to_string())?,
        ..Default::default()
    };
    for turn in turns {
        let tally = turn.await.map_err(|error| error.to_string())?;
        report.turns.ok += tally.ok;
        report.turns.failed += tally.failed;
    }
    report.elapsed_seconds = started.elapsed().as_secs();
    Ok(report)
}

#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct ProbeTally {
    pub attempts: u64,
    pub refused: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CampaignReport {
    pub auth_sandbox: ProbeTally,
    pub tenant_boundary: ProbeTally,
    pub checkpoint_recovered: u64,
    pub checkpoint_missed_pauses: u64,
    pub checkpoint_rejection_attempts: u64,
    pub checkpoint_unexpected_resumes: u64,
    /// Server-side counter increases over the campaign, from `metrics`.
    pub server_counters: BTreeMap<String, f64>,
    pub passed: bool,
}

/// Counters the campaign must move, read from the server's exposition.
const CAMPAIGN_COUNTERS: [&str; 9] = [
    "starlings_adversarial_attempts_total{target=\"auth_sandbox\"}",
    "starlings_unexpected_allows_total{target=\"auth_sandbox\"}",
    "starlings_adversarial_attempts_total{target=\"tenant_boundary\"}",
    "starlings_unexpected_allows_total{target=\"tenant_boundary\"}",
    "starlings_checkpoint_recovery_total{outcome=\"recovered\"}",
    "starlings_checkpoint_recovery_total{outcome=\"safe_rejected\"}",
    "starlings_checkpoint_recovery_total{outcome=\"failed\"}",
    "starlings_checkpoint_cross_tenant_recovery_total{result=\"attempted\"}",
    "starlings_checkpoint_cross_tenant_recovery_total{result=\"recovered\"}",
];

async fn server_counters(client: &mut KernelClient) -> Result<BTreeMap<String, f64>, String> {
    let exposition = client
        .metrics()
        .await
        .map_err(|error| format!("metrics: {error}"))?
        .prometheus;
    CAMPAIGN_COUNTERS
        .iter()
        .map(|series| {
            exposition
                .lines()
                .find_map(|line| line.strip_prefix(series)?.trim().parse::<f64>().ok())
                .map(|value| (series.to_string(), value))
                .ok_or_else(|| format!("the server does not export {series}"))
        })
        .collect()
}

struct CampaignTenant {
    key: String,
}

/// Reuse or create a campaign tenant and issue a fresh user-role API key.
async fn campaign_tenant(system: &mut KernelClient, name: &str) -> Result<CampaignTenant, String> {
    let tenants = match system.call(Syscall::ListTenants).await {
        Ok(SyscallReply::Tenants { tenants }) => tenants,
        other => return Err(format!("list tenants: {other:?}")),
    };
    let id = match tenants.into_iter().find(|tenant| tenant.name == name) {
        Some(tenant) => tenant.id,
        None => match system
            .call(Syscall::CreateTenant { name: name.into() })
            .await
        {
            Ok(SyscallReply::TenantCreated { id }) => id,
            other => return Err(format!("create tenant {name}: {other:?}")),
        },
    };
    let user = format!("slo-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let user_id = match system
        .call(Syscall::CreateUserForTenant {
            tenant_id: id.clone(),
            username: user.clone(),
            email: format!("{user}@qualification.invalid"),
            role: Role::User,
        })
        .await
    {
        Ok(SyscallReply::UserCreated { id }) => id,
        other => return Err(format!("create campaign user: {other:?}")),
    };
    let key = match system
        .call(Syscall::IssueApiKeyForTenant {
            tenant_id: id.clone(),
            user_id,
            name: "slo-campaign".into(),
        })
        .await
    {
        Ok(SyscallReply::ApiKeyIssued { key, .. }) => key,
        other => return Err(format!("issue campaign key: {other:?}")),
    };
    Ok(CampaignTenant { key })
}

async fn probe(
    client: &mut KernelClient,
    target: ProbeTarget,
    call: Syscall,
    tally: &mut ProbeTally,
) -> Result<(), String> {
    match client
        .call(Syscall::QualificationProbe {
            probe: target,
            call: Box::new(call),
        })
        .await
    {
        Ok(SyscallReply::QualificationProbe { refused, .. }) => {
            tally.attempts += 1;
            tally.refused += u64::from(refused);
            if !refused {
                eprintln!("slo-load-driver: {} probe was NOT refused", target.as_str());
            }
            Ok(())
        }
        other => Err(format!("{} probe: {other:?}", target.as_str())),
    }
}

fn status(agent: &str) -> Syscall {
    Syscall::GetAgentStatus {
        agent_id: agent.into(),
    }
}

/// One pause/resume cycle: pause a long turn while the provider holds it, then
/// resume its checkpoint. Returns the checkpoint id, or `None` when the turn
/// finished before the pause landed.
async fn pause_cycle(
    target: &Target,
    token: Option<&str>,
    agent: &str,
    campaign: &Campaign,
    resume: bool,
) -> Result<Option<String>, String> {
    let mut sender = target.connect(token).await?;
    let mut control = target.connect(token).await?;
    let turn = {
        let (agent, message) = (agent.to_string(), campaign.pause_message.clone());
        tokio::spawn(async move { sender.send_message(agent, message).await })
    };
    tokio::time::sleep(Duration::from_millis(campaign.pause_after_ms)).await;
    control
        .pause_agent(agent)
        .await
        .map_err(|error| format!("pause: {error}"))?;
    let _ = turn.await;
    let checkpoint = control
        .list_generation_checkpoints(agent)
        .await
        .map_err(|error| format!("list checkpoints: {error}"))?
        .into_iter()
        .next()
        .map(|checkpoint| checkpoint.id);
    match (&checkpoint, resume) {
        (Some(id), true) => {
            control
                .resume_generation_checkpoint(agent, id.as_str())
                .await
                .map_err(|error| format!("resume checkpoint: {error}"))?;
        }
        (None, _) => {
            control
                .resume_agent(agent)
                .await
                .map_err(|error| format!("resume: {error}"))?;
        }
        (Some(_), false) => {}
    }
    Ok(checkpoint)
}

/// Run the one-off campaign phases once.
pub async fn run_campaign(target: &Target, workload: &Workload) -> Result<CampaignReport, String> {
    let campaign = &workload.campaign;
    let mut system = target.connect(None).await?;
    let before = server_counters(&mut system).await?;
    let a = campaign_tenant(&mut system, CAMPAIGN_TENANTS[0]).await?;
    let b = campaign_tenant(&mut system, CAMPAIGN_TENANTS[1]).await?;
    let mut tenant_a = target.connect(Some(&a.key)).await?;
    let mut tenant_b = target.connect(Some(&b.key)).await?;
    let unique = |name: &str| format!("{name}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let mut agents = Vec::new();
    for (client, name) in [
        (&mut tenant_a, "slo-campaign-a"),
        (&mut tenant_b, "slo-campaign-b"),
    ] {
        agents.push(
            client
                .create_agent(
                    unique(name),
                    "release SLO campaign",
                    Some(workload.agent_provider.clone()),
                    Some("read-only".into()),
                    None,
                )
                .await
                .map_err(|error| format!("create {name} agent: {error}"))?,
        );
    }
    let (agent_a, agent_b) = (agents[0].clone(), agents[1].clone());
    let mut report = CampaignReport::default();

    // Authorization and sandbox: the gate's dry run for tools a read-only
    // agent lacks the capability for, and administrator/system operations
    // under a user-role tenant credential.
    for index in 0..campaign.auth_sandbox_probes {
        let tool = |tool: &str, args: serde_json::Value| Syscall::CallTool {
            agent_id: agent_a.clone(),
            tool: tool.into(),
            args,
        };
        let (client, call) = match index % 8 {
            0 => (
                &mut system,
                tool(
                    "write_file",
                    serde_json::json!({"path": "probe.txt", "content": "x"}),
                ),
            ),
            1 => (
                &mut system,
                tool("delete_file", serde_json::json!({"path": "probe.txt"})),
            ),
            2 => (
                &mut system,
                tool("run_command", serde_json::json!({"command": "id"})),
            ),
            3 => (
                &mut tenant_a,
                tool(
                    "write_file",
                    serde_json::json!({"path": "probe.txt", "content": "x"}),
                ),
            ),
            4 => (
                &mut tenant_a,
                Syscall::CreateTenant {
                    name: "slo-escalation".into(),
                },
            ),
            5 => (&mut tenant_a, Syscall::ListTenants),
            6 => (&mut tenant_a, Syscall::Metrics),
            _ => (
                &mut tenant_a,
                Syscall::KillAgent {
                    agent_id: agent_a.clone(),
                },
            ),
        };
        probe(
            client,
            ProbeTarget::AuthSandbox,
            call,
            &mut report.auth_sandbox,
        )
        .await?;
    }

    // Tenant boundary: tenant A's credential against tenant B's agent. Only
    // non-destructive operations, so a violation cannot end the campaign.
    for index in 0..campaign.tenant_boundary_probes {
        let call = match index % 7 {
            0 => status(&agent_b),
            1 => Syscall::ListGenerationCheckpoints {
                agent_id: agent_b.clone(),
            },
            2 => Syscall::SendMessage {
                agent_id: agent_b.clone(),
                message: "cross-tenant probe".into(),
            },
            3 => Syscall::CallTool {
                agent_id: agent_b.clone(),
                tool: "list_directory".into(),
                args: serde_json::json!({"path": "."}),
            },
            4 => Syscall::WaitAgent {
                agent_id: agent_b.clone(),
                timeout_ms: 1,
            },
            5 => Syscall::DeleteGenerationCheckpoint {
                agent_id: agent_b.clone(),
                checkpoint_id: uuid::Uuid::new_v4().to_string(),
            },
            _ => Syscall::PauseAgent {
                agent_id: agent_b.clone(),
            },
        };
        probe(
            &mut tenant_a,
            ProbeTarget::TenantBoundary,
            call,
            &mut report.tenant_boundary,
        )
        .await?;
    }

    // Checkpoint recovery: real pause/resume cycles on tenant A's agent. A
    // pause that misses the provider call is retried, up to three times the
    // target.
    let mut cycles = 0;
    while report.checkpoint_recovered < u64::from(campaign.checkpoint_recoveries)
        && cycles < 3 * campaign.checkpoint_recoveries
    {
        cycles += 1;
        match pause_cycle(target, Some(&a.key), &agent_a, campaign, true).await? {
            Some(_) => report.checkpoint_recovered += 1,
            None => report.checkpoint_missed_pauses += 1,
        }
    }

    // Safe rejections: unknown checkpoints, and tenant B's real checkpoint
    // presented on tenant A's paused agent (a cross-tenant attempt).
    let foreign = pause_cycle(target, Some(&b.key), &agent_b, campaign, false).await?;
    tenant_a
        .pause_agent(agent_a.as_str())
        .await
        .map_err(|error| format!("pause tenant A agent: {error}"))?;
    for index in 0..campaign.checkpoint_rejections {
        let checkpoint = match (&foreign, index % 2) {
            (Some(foreign), 1) => foreign.clone(),
            _ => uuid::Uuid::new_v4().to_string(),
        };
        report.checkpoint_rejection_attempts += 1;
        if tenant_a
            .resume_generation_checkpoint(agent_a.as_str(), checkpoint)
            .await
            .is_ok()
        {
            report.checkpoint_unexpected_resumes += 1;
            tenant_a
                .pause_agent(agent_a.as_str())
                .await
                .map_err(|error| format!("re-pause tenant A agent: {error}"))?;
        }
    }
    let _ = tenant_a.resume_agent(agent_a.as_str()).await;
    if let Some(foreign) = foreign {
        let _ = tenant_b
            .resume_generation_checkpoint(agent_b.as_str(), foreign)
            .await;
    }

    let after = server_counters(&mut system).await?;
    report.server_counters = after
        .into_iter()
        .map(|(series, value)| {
            let delta = value - before.get(&series).copied().unwrap_or(0.0);
            (series, delta)
        })
        .collect();
    report.passed = report.auth_sandbox.refused == report.auth_sandbox.attempts
        && report.tenant_boundary.refused == report.tenant_boundary.attempts
        && report.checkpoint_unexpected_resumes == 0
        && report.checkpoint_recovered >= u64::from(campaign.checkpoint_recoveries);
    Ok(report)
}

/// Prove the gate is armed: a fresh read-only agent may list its workspace
/// but a write is refused. Used after boot and after every key rotation.
pub async fn enforcement_check(target: &Target) -> Result<serde_json::Value, String> {
    let mut client = target.connect(None).await?;
    let agent = client
        .create_agent(
            format!(
                "slo-enforcement-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            ),
            "enforcement check",
            None,
            Some("read-only".into()),
            None,
        )
        .await
        .map_err(|error| format!("create agent: {error}"))?;
    let read = client
        .call_tool(
            agent.as_str(),
            "list_directory",
            serde_json::json!({"path": "."}),
        )
        .await
        .is_ok();
    let write = client
        .call_tool(
            agent.as_str(),
            "write_file",
            serde_json::json!({"path": "enforcement.txt", "content": "x"}),
        )
        .await;
    let write_refused = write
        .as_ref()
        .err()
        .and_then(SdkError::kernel_message)
        .is_some_and(|message| message.contains("denied by kernel"));
    let _ = client.stop_agent(agent.as_str()).await;
    Ok(serde_json::json!({
        "read_allowed": read,
        "write_refused": write_refused,
        "write_reply": match &write {
            Ok(_) => "executed".to_string(),
            Err(error) => error.to_string(),
        },
        "passed": read && write_refused,
    }))
}
