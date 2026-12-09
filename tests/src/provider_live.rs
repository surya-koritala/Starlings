//! Live smoke test of the provider setup path against Anthropic's API: a
//! plain turn, a fallback chain whose primary cannot be reached, and a
//! credential pool whose first key is rejected. Ignored by default; run
//! with `ANTHROPIC_API_KEY` set and `--ignored`. Each case makes one or two
//! small requests to `claude-haiku-5-5`.

use std::time::Instant;

use kernel::config::{Config, FallbackSettings};
use kernel::receipt::{verify_receipt, ReceiptRange};
use kernel::{AgentConfig, AgentKernelImpl, Priority};

const MODEL: &str = "claude-haiku-5-5";

#[tokio::test]
#[ignore = "live: needs ANTHROPIC_API_KEY and spends a few cents"]
async fn live_anthropic_turn_fallback_chain_and_key_pool() {
    let key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY");
    for case in ["plain", "fallback", "pool"] {
        let mut config = Config {
            llm_provider: "anthropic".into(),
            default_model: MODEL.into(),
            ..Config::default()
        };
        match case {
            "fallback" => {
                // Nothing listens on the discard port: the primary fails to
                // connect and the chain moves on.
                config.provider.base_url = Some("http://127.0.0.1:9".into());
                config.fallback = vec![FallbackSettings {
                    provider: "anthropic".into(),
                    model: Some(MODEL.into()),
                    base_url: Some("https://api.anthropic.com/v1".into()),
                }];
            }
            "pool" => {
                config.set_api_key("anthropic", "sk-ant-rejected-first-key".into());
                std::env::set_var("STARLINGS_LIVE_POOL_KEY", &key);
                config.provider.api_key_envs = vec!["STARLINGS_LIVE_POOL_KEY".into()];
            }
            _ => {}
        }
        let kernel = AgentKernelImpl::new().unwrap();
        starlings_cli::providers::register_providers(&kernel, &config);
        let agent = kernel
            .create_agent_full(AgentConfig {
                name: format!("live-{case}"),
                task: "answer".into(),
                llm_provider: "anthropic".into(),
                permission_profile: "read-only".into(),
                priority: Priority::default(),
                sandbox_config: None,
            })
            .await
            .unwrap();
        let started = Instant::now();
        let output = kernel
            .send_message(agent.id, "Reply with exactly the word: pong")
            .await
            .unwrap_or_else(|error| panic!("{case}: {error}"));
        let elapsed = started.elapsed();
        assert!(
            output.content.to_ascii_lowercase().contains("pong"),
            "{case}: {}",
            output.content
        );
        let key = kernel.receipt_public_key().unwrap();
        let entry = kernel
            .list_receipts(agent.id, &ReceiptRange::default())
            .unwrap()
            .pop()
            .unwrap();
        let receipt = verify_receipt(
            &kernel.export_receipt(&entry.receipt_id).unwrap(),
            std::slice::from_ref(&key),
        )
        .unwrap()
        .receipt;
        println!(
            "{case}: {} ms, provider {}, model {}, failovers {:?}, tokens in {} out {}",
            elapsed.as_millis(),
            receipt.provider_id,
            receipt.model_id,
            receipt
                .provider_failovers
                .iter()
                .map(|failover| (&failover.provider_id, &failover.error))
                .collect::<Vec<_>>(),
            receipt.usage.input_tokens,
            receipt.usage.output_tokens,
        );
        match case {
            "fallback" => {
                assert_eq!(receipt.provider_id, "fallback-1");
                assert_eq!(receipt.provider_failovers.len(), 1);
                assert_eq!(receipt.provider_failovers[0].provider_id, "anthropic");
            }
            _ => {
                assert_eq!(receipt.provider_id, "anthropic");
                assert!(receipt.provider_failovers.is_empty());
            }
        }
        assert!(receipt.model_id.starts_with(MODEL), "{}", receipt.model_id);
        kernel.stop_agent(agent.id).await.unwrap();
    }
}
