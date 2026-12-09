//! Further hosted services that speak the chat-completions API, each a
//! preset of [`OpenAiCompatibleAdapter`](crate::openai_compatible::OpenAiCompatibleAdapter),
//! and the context windows of well-known model families, used for a model
//! neither a preset hint nor the provider's listing describes.

use crate::openai_compatible::HostedPreset;

/// Presets beyond [`HOSTED_PRESETS`](crate::openai_compatible::HOSTED_PRESETS).
/// A model's window comes from the provider's listing, then
/// [`family_context_window`].
pub const MORE_HOSTED_PRESETS: &[HostedPreset] = &[
    HostedPreset {
        id: "minimax",
        name: "MiniMax",
        base_url: "https://api.minimax.io/v1",
        key_env: &["MINIMAX_API_KEY"],
        default_model: "MiniMax-M4",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "minimax-cn",
        name: "MiniMax (China)",
        base_url: "https://api.minimaxi.com/v1",
        key_env: &["MINIMAX_CN_API_KEY", "MINIMAX_API_KEY"],
        default_model: "MiniMax-M4",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "moonshot",
        name: "Moonshot AI (Kimi)",
        base_url: "https://api.moonshot.ai/v1",
        key_env: &["MOONSHOT_API_KEY", "KIMI_API_KEY"],
        default_model: "kimi-k3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "moonshot-cn",
        name: "Moonshot AI (China)",
        base_url: "https://api.moonshot.cn/v1",
        key_env: &["MOONSHOT_CN_API_KEY", "KIMI_CN_API_KEY"],
        default_model: "kimi-k3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "kimi-coding",
        name: "Kimi coding plan",
        base_url: "https://api.kimi.com/coding/v1",
        key_env: &["KIMI_CODING_API_KEY", "KIMI_API_KEY"],
        default_model: "kimi-k3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "zai",
        name: "Z.AI (GLM)",
        base_url: "https://api.z.ai/api/paas/v4",
        key_env: &["ZAI_API_KEY", "Z_AI_API_KEY", "GLM_API_KEY"],
        default_model: "glm-5.3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "alibaba",
        name: "Alibaba Cloud Model Studio",
        base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        key_env: &["DASHSCOPE_API_KEY"],
        default_model: "qwen3.8-max",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "alibaba-cn",
        name: "Alibaba Cloud Model Studio (China)",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        key_env: &["DASHSCOPE_CN_API_KEY", "DASHSCOPE_API_KEY"],
        default_model: "qwen3.8-max",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "alibaba-coding-plan",
        name: "Alibaba Cloud coding plan",
        base_url: "https://coding-intl.dashscope.aliyuncs.com/v1",
        key_env: &["ALIBABA_CODING_PLAN_API_KEY", "DASHSCOPE_API_KEY"],
        default_model: "qwen3-coder-plus",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "deepinfra",
        name: "DeepInfra",
        base_url: "https://api.deepinfra.com/v1/openai",
        key_env: &["DEEPINFRA_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "nvidia",
        name: "NVIDIA NIM",
        base_url: "https://integrate.api.nvidia.com/v1",
        key_env: &["NVIDIA_API_KEY"],
        default_model: "nvidia/nemotron-3-super-120b-a12b",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "ollama-cloud",
        name: "Ollama Cloud",
        base_url: "https://ollama.com/v1",
        key_env: &["OLLAMA_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "ai-gateway",
        name: "Vercel AI Gateway",
        base_url: "https://ai-gateway.vercel.sh/v1",
        key_env: &["AI_GATEWAY_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "novita",
        name: "Novita AI",
        base_url: "https://api.novita.ai/openai/v1",
        key_env: &["NOVITA_API_KEY"],
        default_model: "moonshotai/kimi-k2.5",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "nebius-token-factory",
        name: "Nebius Token Factory",
        base_url: "https://api.tokenfactory.nebius.com/v1",
        key_env: &["NEBIUS_API_KEY", "NEBIUS_TOKEN_FACTORY_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "gmi",
        name: "GMI Cloud",
        base_url: "https://api.gmi-serving.com/v1",
        key_env: &["GMI_API_KEY"],
        default_model: "zai-org/GLM-5.1-FP8",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "arcee",
        name: "Arcee AI",
        base_url: "https://api.arcee.ai/api/v1",
        key_env: &["ARCEEAI_API_KEY"],
        default_model: "trinity-large-preview",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "upstage",
        name: "Upstage",
        base_url: "https://api.upstage.ai/v1",
        key_env: &["UPSTAGE_API_KEY"],
        default_model: "solar-pro3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "stepfun",
        name: "StepFun",
        base_url: "https://api.stepfun.ai/step_plan/v1",
        key_env: &["STEPFUN_API_KEY"],
        default_model: "step-3.7-flash",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "tencent-tokenhub",
        name: "Tencent TokenHub",
        base_url: "https://tokenhub.tencentmaas.com/v1",
        key_env: &["TOKENHUB_API_KEY"],
        default_model: "hy3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "xiaomi",
        name: "Xiaomi MiMo",
        base_url: "https://api.xiaomimimo.com/v1",
        key_env: &["XIAOMI_API_KEY"],
        default_model: "mimo-v2.6-pro",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "kilocode",
        name: "Kilo Code gateway",
        base_url: "https://api.kilo.ai/api/gateway",
        key_env: &["KILOCODE_API_KEY"],
        default_model: "anthropic/claude-sonnet-4.6",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "opencode-zen",
        name: "OpenCode Zen",
        base_url: "https://opencode.ai/zen/v1",
        key_env: &["OPENCODE_ZEN_API_KEY"],
        default_model: "kimi-k3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "opencode-go",
        name: "OpenCode Go",
        base_url: "https://opencode.ai/zen/go/v1",
        key_env: &["OPENCODE_GO_API_KEY"],
        default_model: "kimi-k3",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "actual",
        name: "Actual",
        base_url: "https://api.actual.inc/v1",
        key_env: &["ACTUAL_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "nous",
        name: "Nous Portal",
        base_url: "https://inference-api.nousresearch.com/v1",
        key_env: &["NOUS_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "qwen-oauth",
        name: "Qwen Portal",
        base_url: "https://portal.qwen.ai/v1",
        key_env: &["QWEN_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "commandcode",
        name: "Command Code",
        base_url: "https://api.commandcode.ai/provider/v1",
        key_env: &["COMMANDCODE_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "router",
        name: "Ramp Router",
        base_url: "https://api.router.com/v1",
        key_env: &["RAMP_ROUTER_API_KEY", "ROUTER_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
    HostedPreset {
        id: "meta-ai",
        name: "Meta AI",
        base_url: "https://api.meta.ai/v1",
        key_env: &["META_API_KEY", "META_MODEL_API_KEY"],
        default_model: "",
        tool_calls: true,
        model_discovery: true,
        json_schema_output: true,
        hints: &[],
    },
];

/// Presets served through the Responses API by default (`[provider] api =
/// "chat"` keeps chat completions where the service has both: xAI).
pub const RESPONSES_PRESETS: &[&str] = &["meta-ai", "router", "xai"];

/// Context windows by model family: the longest name found in the model id
/// (after any `vendor/` prefix, case ignored) gives the window.
const FAMILY_WINDOWS: &[(&str, u32)] = &[
    ("claude-fable", 1_000_000),
    ("claude-mythos", 1_000_000),
    ("claude-opus-5", 1_000_000),
    ("claude-sonnet-5", 1_000_000),
    ("claude-haiku-5", 1_000_000),
    ("claude-opus-4-8", 1_000_000),
    ("claude-opus-4.8", 1_000_000),
    ("claude-opus-4-7", 1_000_000),
    ("claude-opus-4.7", 1_000_000),
    ("claude-opus-4-6", 1_000_000),
    ("claude-opus-4.6", 1_000_000),
    ("claude-sonnet-4-6", 1_000_000),
    ("claude-sonnet-4.6", 1_000_000),
    ("claude", 200_000),
    ("gpt-6", 1_050_000),
    ("gpt-5.6", 1_050_000),
    ("gpt-5.5", 1_050_000),
    ("gpt-5.4-nano", 400_000),
    ("gpt-5.4-mini", 400_000),
    ("gpt-5.4", 1_050_000),
    ("gpt-5", 400_000),
    ("gpt-4.1", 1_047_576),
    ("gpt-4", 128_000),
    ("gpt-oss", 131_072),
    ("gemini", 1_048_576),
    ("gemma-4", 256_000),
    ("gemma4", 256_000),
    ("gemma-3", 131_072),
    ("deepseek-v4", 1_000_000),
    ("deepseek-chat", 1_000_000),
    ("deepseek-reasoner", 1_000_000),
    ("deepseek-flash", 1_000_000),
    ("deepseek", 128_000),
    ("llama", 131_072),
    ("muse-spark", 1_048_576),
    ("qwen3.8", 1_000_000),
    ("qwen3.7-plus", 1_048_576),
    ("qwen3.6-plus", 1_048_576),
    ("qwen3-coder-plus", 1_000_000),
    ("qwen3-coder", 262_144),
    ("qwen3-max", 262_144),
    ("qwen", 131_072),
    ("minimax-m4", 1_000_000),
    ("minimax-m3", 1_000_000),
    ("minimax", 204_800),
    ("glm-5.3", 1_048_576),
    ("glm-5.2", 1_048_576),
    ("glm-5.1", 204_800),
    ("glm-5", 204_800),
    ("glm-4.7", 204_800),
    ("glm-4.6", 204_800),
    ("glm", 202_752),
    ("grok-4-fast", 2_000_000),
    ("grok-4.20", 1_000_000),
    ("grok-4.3", 1_000_000),
    ("grok-4.5", 500_000),
    ("grok-4.6", 500_000),
    ("grok-4.7", 500_000),
    ("grok-code-fast", 256_000),
    ("grok-4", 256_000),
    ("grok", 131_072),
    ("kimi-k3", 1_048_576),
    ("kimi", 262_144),
    ("solar-pro3", 131_072),
    ("solar-pro2", 65_536),
    ("solar-mini", 32_768),
    ("hy4", 1_048_576),
    ("hy3", 262_144),
    ("nemotron-3.5-lightning", 1_000_000),
    ("nemotron-3.5-super", 1_000_000),
    ("nemotron", 131_072),
    ("mistral-large", 131_072),
    ("mistral-medium", 131_072),
    ("mistral-small", 131_072),
    ("codestral", 262_144),
];

/// The context window of `model`'s family, when the family is known.
pub fn family_context_window(model: &str) -> Option<u32> {
    let id = model.to_ascii_lowercase();
    let id = id.rsplit('/').next().unwrap_or(&id);
    FAMILY_WINDOWS
        .iter()
        .filter(|(family, _)| id.contains(family))
        .max_by_key(|(family, _)| family.len())
        .map(|(_, window)| *window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai_compatible::{all_hosted_presets, hosted_preset, OpenAiCompatibleAdapter};
    use kernel::connector::{LlmProviderAdapter, StandardMessage};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn the_longest_family_name_wins() {
        assert_eq!(family_context_window("glm-5.3-flash"), Some(1_048_576));
        assert_eq!(family_context_window("zai-org/GLM-5.1-FP8"), Some(204_800));
        assert_eq!(
            family_context_window("anthropic/claude-sonnet-4.6"),
            Some(1_000_000)
        );
        assert_eq!(family_context_window("claude-haiku-4-5"), Some(200_000));
        assert_eq!(family_context_window("moonshotai/kimi-k2.5"), Some(262_144));
        assert_eq!(family_context_window("some-new-model"), None);
    }

    #[test]
    fn preset_ids_are_unique_and_addresses_are_https() {
        let mut ids: Vec<&str> = all_hosted_presets().map(|preset| preset.id).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "a preset id is repeated");
        for preset in all_hosted_presets() {
            assert!(preset.base_url.starts_with("https://"), "{}", preset.id);
            assert!(!preset.base_url.ends_with('/'), "{}", preset.id);
            assert!(!preset.key_env.is_empty(), "{}", preset.id);
            assert_eq!(hosted_preset(preset.id), Some(preset));
        }
    }

    /// Every preset sends the request its fixture describes: the path under
    /// its address, the key as a bearer token, and the model.
    #[tokio::test]
    async fn every_preset_sends_the_request_shape_of_its_fixture() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/hosted_presets.json")).unwrap();
        for preset in all_hosted_presets() {
            let fixture = &fixtures[preset.id];
            assert!(fixture.is_object(), "no fixture for preset {}", preset.id);
            assert_eq!(fixture["base_url"], preset.base_url, "{}", preset.id);
            let server = MockServer::start().await;
            // The address path of the preset is kept under the mock server.
            let prefix = preset
                .base_url
                .splitn(4, '/')
                .nth(3)
                .map(|rest| format!("/{rest}"))
                .unwrap_or_default();
            assert_eq!(
                fixture["path"],
                format!("{prefix}/chat/completions"),
                "{}",
                preset.id
            );
            Mock::given(method("POST"))
                .and(path(format!("{prefix}/chat/completions")))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4}
                })))
                .mount(&server)
                .await;
            let model = fixture["body"]["model"].as_str().unwrap();
            let adapter = OpenAiCompatibleAdapter::hosted(preset, "test-key", model)
                .with_base_url(format!("{}{prefix}", server.uri()));
            let session = adapter.create_session().await.unwrap();
            let reply = session
                .send(vec![StandardMessage::user("hello")])
                .await
                .unwrap_or_else(|error| panic!("{}: {error}", preset.id));
            assert_eq!(reply.content, "ok");
            let requests = server.received_requests().await.unwrap();
            let request = &requests[0];
            assert_eq!(
                request.headers["authorization"].to_str().unwrap(),
                fixture["headers"]["authorization"].as_str().unwrap(),
                "{}",
                preset.id
            );
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["model"], fixture["body"]["model"], "{}", preset.id);
            assert_eq!(
                body["messages"], fixture["body"]["messages"],
                "{}",
                preset.id
            );
        }
    }
}
