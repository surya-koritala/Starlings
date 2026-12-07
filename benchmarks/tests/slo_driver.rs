//! The release-SLO load driver against an in-process wire server: the steady
//! phase moves every 24-hour SLI source and the campaign phase produces tagged
//! probes and checkpoint recoveries with no unexpected allow.

use std::sync::Arc;
use std::time::Duration;

use kernel::connector::{
    LlmProviderAdapter, LlmRequestOptions, LlmResponse, LlmSession, LlmUsage, ProviderType,
    StandardMessage, ToolDefinition,
};
use kernel::metrics::MetricsSnapshot;
use kernel::syscall_server::SyscallServer;
use kernel::{AgentKernelImpl, ConnectorError, ProviderId};
use os_benchmark::slo_driver::{run_campaign, run_steady, Target, Workload};
use starlings_sdk::ConnectionProfile;

const PROVIDER: &str = "slo-test-provider";

/// Answers short prompts at once and holds long ones for two seconds, so a
/// pause lands while the provider is busy.
struct SloProvider;
struct SloSession(ProviderId);

#[async_trait::async_trait]
impl LlmSession for SloSession {
    async fn send(&self, messages: Vec<StandardMessage>) -> Result<LlmResponse, ConnectorError> {
        self.send_with_tools(messages, &[]).await
    }

    async fn send_with_tools(
        &self,
        messages: Vec<StandardMessage>,
        _tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        if messages
            .iter()
            .any(|message| message.content.contains("numbered list"))
        {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Ok(LlmResponse {
            provider_metadata: None,
            content: "ok".into(),
            finish_reason: Some("stop".into()),
            tokens_used: 3,
            usage: LlmUsage::reported(2, 1, 0),
            tool_calls: Vec::new(),
        })
    }

    async fn send_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        _options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        self.send_with_tools(messages, tools).await
    }

    fn enforces_max_output_tokens(&self) -> bool {
        true
    }

    fn provider_id(&self) -> &ProviderId {
        &self.0
    }

    fn model_id(&self) -> &str {
        "slo-test-model"
    }
}

#[async_trait::async_trait]
impl LlmProviderAdapter for SloProvider {
    fn id(&self) -> &ProviderId {
        static ID: std::sync::OnceLock<ProviderId> = std::sync::OnceLock::new();
        ID.get_or_init(|| PROVIDER.into())
    }

    fn name(&self) -> &str {
        PROVIDER
    }

    fn provider_type(&self) -> ProviderType {
        ProviderType::Local
    }

    async fn is_available(&self) -> bool {
        true
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(SloSession(PROVIDER.into())))
    }

    fn translate_to_provider(&self, message: &StandardMessage) -> serde_json::Value {
        serde_json::json!({"role": message.role, "content": message.content})
    }

    fn translate_from_provider(&self, value: &serde_json::Value) -> Option<StandardMessage> {
        Some(StandardMessage::assistant(value.get("content")?.as_str()?))
    }
}

fn smoke_workload() -> Workload {
    let mut workload = Workload::parse(include_str!("../slo-workload.toml")).unwrap();
    workload.check_slo_volumes().unwrap();
    workload.agent_provider = PROVIDER.into();
    workload.control_requests_per_minute = 1_200;
    workload.agent_turns_per_minute = 600;
    workload.tool_calls_per_minute = 600;
    workload.campaign.auth_sandbox_probes = 16;
    workload.campaign.tenant_boundary_probes = 14;
    workload.campaign.checkpoint_recoveries = 2;
    workload.campaign.checkpoint_rejections = 4;
    workload.campaign.pause_after_ms = 300;
    assert!(workload.check_slo_volumes().is_err());
    workload
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn driver_moves_every_sli_source_and_probes_are_all_refused() {
    let kernel = Arc::new(AgentKernelImpl::new().unwrap());
    kernel.register_provider(Arc::new(SloProvider)).unwrap();
    kernel.set_qualification_probes(true);
    let server = SyscallServer::bind(Arc::clone(&kernel), "127.0.0.1:0")
        .await
        .unwrap();
    let target = Target {
        profile: ConnectionProfile::plaintext(server.local_addr().unwrap().to_string()),
        system_token: None,
    };
    let serving = tokio::spawn(server.serve());
    let workload = smoke_workload();

    let steady = run_steady(&target, &workload, Some(Duration::from_secs(3)))
        .await
        .unwrap();
    assert!(steady.control.ok > 0 && steady.turns.ok > 0 && steady.tools.ok > 0);
    assert_eq!(
        steady.control.failed + steady.turns.failed + steady.tools.failed,
        0,
        "{steady:?}"
    );
    let metrics = MetricsSnapshot::collect(&kernel);
    let text = metrics.render_prometheus();
    assert!(metrics.turn_admitted_total >= steady.turns.ok);
    assert!(metrics.llm_calls.success >= steady.turns.ok);
    assert_eq!(metrics.turn_starvation_total, 0);
    let count = |class: &str| {
        text.lines()
            .find_map(|line| {
                line.strip_prefix(&format!(
                    "starlings_request_class_duration_seconds_count{{class=\"{class}\",outcome=\"success\"}} "
                ))
            })
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap()
    };
    assert!(count("control") >= steady.control.ok);
    assert!(count("agent") >= steady.turns.ok + steady.tools.ok);
    assert!(text.contains(&format!(
        "starlings_requests_total{{subsystem=\"tool\",outcome=\"success\"}} {}\n",
        steady.tools.ok
    )));
    // A supervised restart reuses the load agents.
    let agents = metrics.agent_count;
    run_steady(&target, &workload, Some(Duration::from_millis(200)))
        .await
        .unwrap();
    assert_eq!(MetricsSnapshot::collect(&kernel).agent_count, agents);

    let campaign = run_campaign(&target, &workload).await.unwrap();
    assert!(campaign.passed, "{campaign:?}");
    assert_eq!(campaign.auth_sandbox.attempts, 16);
    assert_eq!(campaign.tenant_boundary.attempts, 14);
    assert_eq!(campaign.checkpoint_recovered, 2);
    let probes = kernel.syscall_gate.probe_stats();
    assert_eq!(probes.auth_sandbox_attempts, 16);
    assert_eq!(probes.auth_sandbox_unexpected_allows, 0);
    assert_eq!(probes.tenant_boundary_attempts, 14);
    assert_eq!(probes.tenant_boundary_violations, 0);
    let recovery = MetricsSnapshot::collect(&kernel).checkpoint_recovery;
    assert!(recovery.recovered >= 2, "{recovery:?}");
    assert!(recovery.safe_rejected >= 4, "{recovery:?}");
    assert_eq!(recovery.failed, 0, "{recovery:?}");
    assert_eq!(recovery.cross_tenant_attempts, 2, "{recovery:?}");
    assert_eq!(recovery.cross_tenant_recoveries, 0);
    assert_eq!(
        campaign.server_counters["starlings_adversarial_attempts_total{target=\"auth_sandbox\"}"],
        16.0
    );

    serving.abort();
}

#[test]
fn checked_in_workload_meets_every_slo_volume() {
    let workload = Workload::parse(include_str!("../slo-workload.toml")).unwrap();
    workload.check_slo_volumes().unwrap();
    // 24-hour volumes the evaluator requires.
    assert!(u64::from(workload.control_requests_per_minute) * 1_440 >= 10_000);
    assert!(u64::from(workload.agent_turns_per_minute) * 1_440 >= 10_000);
    assert!(u64::from(workload.tool_calls_per_minute) * 1_440 >= 1_000);
    assert!(Workload::parse("schema_version = 2").is_err());
}

// The deployment runs in a Linux container; its paths are POSIX-absolute.
#[cfg(unix)]
#[test]
fn frozen_deployment_config_loads() {
    let config =
        kernel::config::Config::from_toml(include_str!("../../deploy/slo/server.toml")).unwrap();
    assert_eq!(config.llm_provider, "local");
    assert!(config.backup.enabled);
    // Backups far fresher than the 25-hour SLO bound.
    assert!(config.backup.interval_seconds <= 3_600);
    assert!(config.storage_encryption.required);
}

#[tokio::test]
async fn enforcement_check_proves_the_gate_is_armed() {
    let kernel = Arc::new(AgentKernelImpl::new().unwrap());
    let server = SyscallServer::bind(Arc::clone(&kernel), "127.0.0.1:0")
        .await
        .unwrap();
    let target = Target {
        profile: ConnectionProfile::plaintext(server.local_addr().unwrap().to_string()),
        system_token: None,
    };
    let serving = tokio::spawn(server.serve());
    let check = os_benchmark::slo_driver::enforcement_check(&target)
        .await
        .unwrap();
    assert_eq!(check["passed"], true, "{check}");
    serving.abort();
}
