# Provider and memory qualification

This document is the evidence contract for
[issue #120](https://github.com/surya-koritala/starlings/issues/120). It
distinguishes code, deterministic fixtures, and live service evidence:

- **Fixture** means a checked-in test against a local HTTP mock.
- **Implemented** means the public runtime path carries the behavior.
- **Live passed** means a protected workflow artifact exercised a real service.
- **Not run** is not a pass.

The current capability-registry maturity remains **Public-API E2E**. The
engineering path is substantially qualified, but this commit has not produced
the protected live-service and provisioned-model artifacts required for
production promotion.

## Provider matrix

`Cancel` means the runtime stops awaiting and drops the hosted request future.
It does not claim that every vendor can prove server-side compute termination.
`Tools` describes native provider request/response fields; the governed
plaintext tool shim is separate.

| Provider | Text fixture | Native stream | Tools / parallel | Usage parsed | Cancel / timeout | Vision / audio | Model/API selection | Live evidence for this commit |
|---|---:|---:|---:|---:|---:|---:|---|---|
| Azure OpenAI | Yes | Yes, SSE | Yes / yes | Input, output, cached | Yes / yes | Images as `image_url` data-URL parts when the deployment reports `vision` (set it with `[provider.capabilities] vision = true`) | Deployment + configured API version | **Not run** |
| OpenAI | Yes | Yes, SSE | Yes / yes | Input, output, cached | Yes / yes | Images as `image_url` data-URL parts when the model reports `vision` | Configured model; OpenAI v1 family | **Not run** |
| Anthropic | Yes | Yes, SSE | Yes / yes | Input, output, cache-read | Yes / yes | Images as base64 `image` blocks (in user messages and tool results) when the model reports `vision` | Configured model; Messages API family | **Live passed** (`claude-haiku-5-5`, 2026-12-08: a turn, a fallback chain whose primary was unreachable, and a key pool whose first key was rejected; `tests/src/provider_live.rs`, ignored by default) |
| Groq | Yes | Yes, SSE | Yes / yes | Prompt, completion, cached when present | Yes / yes | User images refused before I/O | Configured model; OpenAI-compatible v1 | **Not run** |
| DeepSeek | Yes | Yes, SSE | Yes / yes | Prompt, completion, cache-hit when present | Yes / yes | User images refused before I/O | Configured model; OpenAI-compatible v1 | **Not run** |
| Gemini | Yes | Yes, SSE | Yes / yes | Prompt, candidate + thought, cached | Yes / yes | Images as `inlineData` parts; a tool's images follow the function responses of its turn. `vision` is on by default | Configured model; GenerateContent v1beta family | **Not run** |
| Hugging Face text generation (default) | Yes | No; bounded non-streaming fallback | No / no; explicit governed shim or reject | Estimated input/output bytes; not provider-reported | Yes / yes | User images refused before I/O | Configured legacy model endpoint | **Not run** |
| Hugging Face chat router (opt-in) | Yes | Yes, SSE | Yes / yes; selected model/provider must support functions | Prompt, completion, cached when supplied | Yes / yes | Images as `image_url` data-URL parts when the model reports `vision` | Configured router endpoint and model:provider | **Not run** |
| vLLM | Yes | Yes, SSE | Yes / yes | Prompt, completion, cached when present | Yes / yes | Images as `image_url` data-URL parts when the model reports `vision` | Configured model; OpenAI-compatible v1 | **Not run** |
| Ollama | Yes | Yes, NDJSON | Yes / yes | Prompt/eval counts when present | Yes / yes | Images as base64 in the message's `images` when `/api/show` (or an override) reports `vision` | Configured endpoint and model; `/api/tags` + `/api/show` discovery | **Not run** |
| Mistral, xAI, Together, Fireworks, Cerebras (presets) | Yes | Yes, SSE | Yes / yes | Prompt, completion, cached when present | Yes / yes | Images as `image_url` parts when the model reports `vision` (listing, built-in hint or override) | Configured model; `GET {base}/models` discovery | **Not run** |
| Perplexity (preset) | Yes | Yes, SSE | No: tools through the prompt tier | Prompt, completion | Yes / yes | Images as `image_url` parts for the Sonar models | Configured model; no model listing | **Not run** |
| Claude on Amazon Bedrock | Yes | No: the whole reply as one delta | Yes / yes | Input, output, cache-read | Yes / yes | Images as base64 `image` blocks when the model reports `vision` | Model id in the `invoke` URL; SigV4 or a Bedrock API key | **Not run** |
| Claude on Google Vertex AI | Yes | Yes, SSE (`streamRawPredict`) | Yes / yes | Input, output, cache-read | Yes / yes | Images as base64 `image` blocks when the model reports `vision` | Project, region and model in the URL; OAuth token | **Not run** |
| OpenAI-compatible (generic), and the `glyd`, `openrouter`, `llamacpp` presets | Yes | Yes, SSE | Yes / yes, or a fallback tier per model | Prompt, completion, cached when present | Yes / yes | Images as `image_url` data-URL parts when the model reports `vision` (the listing or an override) | Configured endpoint and model; `GET {base}/models` discovery | **Not run** |
| Candle/GGUF | Controlled decoder/drain fixtures; gated real-model test | Yes, token decode | No / no | Generated-token count; no input usage | Cooperative decode cancellation / wall timeout | User images refused before I/O | CPU, quantized Llama-family GGUF; Simple, ChatML, or Llama 3 template | **Not run** |

No adapter advertises audio. Every adapter whose provider has a model-listing
endpoint implements model discovery (`model_discovery` is true exactly for
these, checked by a test over every adapter; see
[Model listing](#model-listing)). Images are part of the message contract: a
`StandardMessage` carries `attachments`, `sha256:<hex>` references to blobs in
the kernel's attachment store (`image/png`, `image/jpeg`, `image/webp`,
`image/gif`, at most 5 MiB each), and the connector fills in the bytes just
before a request. The OpenAI, OpenAI-compatible (and every preset), vLLM,
Hugging Face chat-router, Anthropic (also on Bedrock and Vertex), Azure OpenAI,
Gemini and Ollama adapters translate them, and only for a model whose
capabilities report `vision`: from discovery (the OpenAI-compatible adapter and
its presets, vLLM and Ollama read per-model capabilities from their listing), a
preset's built-in hint for a well-known model, or `[provider.capabilities]
vision = true`. Gemini defaults to `true`; every other adapter's default is
`false`. Groq, DeepSeek, the Hugging Face text-generation endpoint and Candle
still refuse images.
`tests/src/vision_attachments.rs` asserts each adapter's exact image part in the
request body.

An image the user sent, on a target that cannot take it (an adapter without
image parts, a model without `vision`, or an undeclared media type), is
refused with the typed `UnsupportedContent` error before any request: failover
skips that target without calling it, and a turn fails with
`invalid_argument`. A tool's image (a screenshot) becomes a text note there
instead, so desktop and browser tools keep working with text-only models. A
request carries the newest 4 images; older ones, and blobs that are gone,
become notes. The prompt estimate charges each image a fixed 5,000 tokens
(`vision::IMAGE_PROMPT_TOKENS`). Every other capability field defaults to
false, so callers cannot infer support from a provider name. See
[Capability-aware model routing](#capability-aware-model-routing).

The live row is a smoke test, not the protected qualification below: one
short turn per case on the build box, each answered in 0.82 to 0.87 s (2,641
input and 4 output tokens). Every other provider, including Claude on Bedrock
and Vertex, is fixture-only in this change.

A green nightly run with an empty provider set retains a dated `not_run` plan
and skips live contracts. It verifies fixture contracts only; it is not live
provider evidence and never permits a production claim. Invalid provider sets
fail, and every explicitly selected live provider must still report `passed`.

## Capability-aware model routing

Starlings is provider-neutral. Every provider below is reached over HTTP
through the same adapter trait, and nothing in the kernel depends on any one
of them. **No preset in this section has been exercised against a live server
in this change**: everything described here is verified with local HTTP mocks
(wiremock) built from each server's documented payloads. Treat field names and
defaults as "implemented to the documentation", not "observed in production".

### Providers and presets

`llm_provider = "openai-compatible"` talks to any server that implements the
OpenAI chat-completions API. The presets are the same adapter with a default
address and starting capabilities filled in; they link no vendor code.

| `llm_provider` | Default address | API key | Starts with | Notes |
|---|---|---|---|---|
| `openai-compatible` | none: set `base_url` (or `OPENAI_COMPATIBLE_BASE_URL`) | optional: `api_keys."openai-compatible"`, the variable named by `api_key_env`, or `OPENAI_COMPATIBLE_API_KEY` | native tools, streaming | Loopback addresses are treated as local for failover routing, anything else as cloud |
| `glyd` | `http://127.0.0.1:8000/v1` (`GLYD_BASE_URL`) | optional: `GLYD_API_KEY` | native tools, JSON-schema output, forced tool choice, reasoning content | Local `glyd serve`. If nothing is listening, the error says so and how to start it |
| `openrouter` | `https://openrouter.ai/api/v1` (`OPENROUTER_BASE_URL`) | required: `OPENROUTER_API_KEY` | native tools; per-model values from its listing | Cloud |
| `llamacpp` | `http://127.0.0.1:8080/v1` (`LLAMACPP_BASE_URL`) | optional: `LLAMACPP_API_KEY` | native tools, JSON-schema output | Also reads `/props` for the context the server was started with |
| `vllm` | `http://localhost:8000/v1` (`VLLM_BASE_URL`) | optional: `VLLM_API_KEY` | native tools, JSON-schema output | Unchanged adapter; now also discovers models and honours `base_url` |
| `lmstudio` | `http://127.0.0.1:1234/v1` (`LMSTUDIO_BASE_URL`) | optional: `LMSTUDIO_API_KEY` | native tools, streaming | LM Studio's server |
| `local` | `http://localhost:11434` (`base_url`, else the older `api_keys.local`) | none | native tools, JSON-schema output | Ollama. A configured `context_window` is sent as `num_ctx` |
| `mistral` | `https://api.mistral.ai/v1` (`MISTRAL_BASE_URL`) | required: `MISTRAL_API_KEY` | native tools, JSON-schema output | Default model `mistral-medium-latest`; the listing's `capabilities` object gives tools and vision |
| `xai` | `https://api.x.ai/v1` (`XAI_BASE_URL`) | required: `XAI_API_KEY` | native tools, JSON-schema output | Default `grok-4` (256K, vision) |
| `together` | `https://api.together.xyz/v1` (`TOGETHER_BASE_URL`) | required: `TOGETHER_API_KEY` | native tools, JSON-schema output | Default `meta-llama/Llama-3.3-70B-Instruct-Turbo` |
| `fireworks` | `https://api.fireworks.ai/inference/v1` (`FIREWORKS_BASE_URL`) | required: `FIREWORKS_API_KEY` | native tools, JSON-schema output | Default `accounts/fireworks/models/llama-v3p3-70b-instruct` |
| `cerebras` | `https://api.cerebras.ai/v1` (`CEREBRAS_BASE_URL`) | required: `CEREBRAS_API_KEY` | native tools, JSON-schema output | Default `gpt-oss-120b` |
| `perplexity` | `https://api.perplexity.ai` (`PERPLEXITY_BASE_URL`) | required: `PERPLEXITY_API_KEY` or `PPLX_API_KEY` | prompt-tier tools, JSON-schema output | Default `sonar-pro`; Sonar answers with web search and has no model listing |
| `bedrock` | `https://bedrock-runtime.<region>.amazonaws.com` | `AWS_BEARER_TOKEN_BEDROCK` (a Bedrock API key), else `AWS_ACCESS_KEY_ID` + `AWS_SECRET_ACCESS_KEY` (+ `AWS_SESSION_TOKEN`) signed with SigV4 | native tools, prompt caching, effort | Claude through the Messages API, any other model (Nova, Llama, Mistral, ...) through Converse; both stream over the AWS event stream. Region from `[provider] region`, `AWS_REGION`, `AWS_DEFAULT_REGION`, else `us-east-1`. Default model `global.anthropic.claude-sonnet-4-5-20250929-v1:0`. `[provider] guardrail_id` (and `guardrail_version`, `DRAFT` when unset) applies a guardrail to every request |
| `vertex` | `https://<region>-aiplatform.googleapis.com/v1` (`global`: `aiplatform.googleapis.com`) | `GOOGLE_VERTEX_ACCESS_TOKEN`, else `gcloud auth print-access-token` (reused for 45 minutes) | native tools, streaming, prompt caching, effort | Claude on Vertex AI; a model whose id starts with `gemini` goes to Gemini on Vertex. Project from `[provider] project`, `ANTHROPIC_VERTEX_PROJECT_ID` or `GOOGLE_CLOUD_PROJECT` (required); region from `[provider] region`, `CLOUD_ML_REGION`, else `global`. Default model `claude-sonnet-4-5@20250929` |

Each hosted preset knows the context window and vision of its well-known
models (`HOSTED_PRESETS` in `crates/adapters/src/openai_compatible.rs`), used
when the provider's listing does not say; a listing value and
`[provider.capabilities]` both win. `starlings setup` lists the providers it
does not show first under "More", and `starlings setup --provider ID` selects
any of them. `/cost` uses list prices for the default models of OpenAI, xAI,
DeepSeek, Groq, Mistral and Perplexity and for Claude under its Anthropic,
Bedrock (`us.anthropic.…-v1:0`) and Vertex (`…@date`) names; any other model
shows no estimate unless a price is configured.

### More hosted presets

Further services that speak the chat-completions API, each the same generic
adapter with its address and key variables filled in
(`crates/adapters/src/hosted_presets.rs`; the request each sends is checked
against `crates/adapters/src/fixtures/hosted_presets.json`). Every one is in
`starlings setup` under "More", is selected with `starlings setup --provider
ID`, and is checked by `starlings doctor`. The address can be replaced with
`[provider] base_url` or `<ID>_BASE_URL` (dashes become underscores:
`AI_GATEWAY_BASE_URL`).

| `llm_provider` | Name | Default address | Key variables | Default model | Tools | JSON schema |
|---|---|---|---|---|---|---|
| `minimax` | MiniMax | `https://api.minimax.io/v1` | `MINIMAX_API_KEY` | `MiniMax-M4` | native | yes |
| `minimax-cn` | MiniMax (China) | `https://api.minimaxi.com/v1` | `MINIMAX_CN_API_KEY`, `MINIMAX_API_KEY` | `MiniMax-M4` | native | yes |
| `moonshot` | Moonshot AI (Kimi) | `https://api.moonshot.ai/v1` | `MOONSHOT_API_KEY`, `KIMI_API_KEY` | `kimi-k3` | native | yes |
| `moonshot-cn` | Moonshot AI (China) | `https://api.moonshot.cn/v1` | `MOONSHOT_CN_API_KEY`, `KIMI_CN_API_KEY` | `kimi-k3` | native | yes |
| `kimi-coding` | Kimi coding plan | `https://api.kimi.com/coding/v1` | `KIMI_CODING_API_KEY`, `KIMI_API_KEY` | `kimi-k3` | native | yes |
| `zai` | Z.AI (GLM) | `https://api.z.ai/api/paas/v4` | `ZAI_API_KEY`, `Z_AI_API_KEY`, `GLM_API_KEY` | `glm-5.3` | native | yes |
| `alibaba` | Alibaba Cloud Model Studio | `https://dashscope-intl.aliyuncs.com/compatible-mode/v1` | `DASHSCOPE_API_KEY` | `qwen3.8-max` | native | yes |
| `alibaba-cn` | Alibaba Cloud Model Studio (China) | `https://dashscope.aliyuncs.com/compatible-mode/v1` | `DASHSCOPE_CN_API_KEY`, `DASHSCOPE_API_KEY` | `qwen3.8-max` | native | yes |
| `alibaba-coding-plan` | Alibaba Cloud coding plan | `https://coding-intl.dashscope.aliyuncs.com/v1` | `ALIBABA_CODING_PLAN_API_KEY`, `DASHSCOPE_API_KEY` | `qwen3-coder-plus` | native | yes |
| `deepinfra` | DeepInfra | `https://api.deepinfra.com/v1/openai` | `DEEPINFRA_API_KEY` | none: set `default_model` | native | yes |
| `nvidia` | NVIDIA NIM | `https://integrate.api.nvidia.com/v1` | `NVIDIA_API_KEY` | `nvidia/nemotron-3-super-120b-a12b` | native | yes |
| `ollama-cloud` | Ollama Cloud | `https://ollama.com/v1` | `OLLAMA_API_KEY` | none: set `default_model` | native | yes |
| `ai-gateway` | Vercel AI Gateway | `https://ai-gateway.vercel.sh/v1` | `AI_GATEWAY_API_KEY` | none: set `default_model` | native | yes |
| `novita` | Novita AI | `https://api.novita.ai/openai/v1` | `NOVITA_API_KEY` | `moonshotai/kimi-k2.5` | native | yes |
| `nebius-token-factory` | Nebius Token Factory | `https://api.tokenfactory.nebius.com/v1` | `NEBIUS_API_KEY`, `NEBIUS_TOKEN_FACTORY_API_KEY` | none: set `default_model` | native | yes |
| `gmi` | GMI Cloud | `https://api.gmi-serving.com/v1` | `GMI_API_KEY` | `zai-org/GLM-5.1-FP8` | native | yes |
| `arcee` | Arcee AI | `https://api.arcee.ai/api/v1` | `ARCEEAI_API_KEY` | `trinity-large-preview` | native | yes |
| `upstage` | Upstage | `https://api.upstage.ai/v1` | `UPSTAGE_API_KEY` | `solar-pro3` | native | yes |
| `stepfun` | StepFun | `https://api.stepfun.ai/step_plan/v1` | `STEPFUN_API_KEY` | `step-3.7-flash` | native | yes |
| `tencent-tokenhub` | Tencent TokenHub | `https://tokenhub.tencentmaas.com/v1` | `TOKENHUB_API_KEY` | `hy3` | native | yes |
| `xiaomi` | Xiaomi MiMo | `https://api.xiaomimimo.com/v1` | `XIAOMI_API_KEY` | `mimo-v2.6-pro` | native | yes |
| `kilocode` | Kilo Code gateway | `https://api.kilo.ai/api/gateway` | `KILOCODE_API_KEY` | `anthropic/claude-sonnet-4.6` | native | yes |
| `opencode-zen` | OpenCode Zen | `https://opencode.ai/zen/v1` | `OPENCODE_ZEN_API_KEY` | `kimi-k3` | native | yes |
| `opencode-go` | OpenCode Go | `https://opencode.ai/zen/go/v1` | `OPENCODE_GO_API_KEY` | `kimi-k3` | native | yes |
| `actual` | Actual | `https://api.actual.inc/v1` | `ACTUAL_API_KEY` | none: set `default_model` | native | yes |
| `nous` | Nous Portal | `https://inference-api.nousresearch.com/v1` | `NOUS_API_KEY` | none: set `default_model` | native | yes |
| `qwen-oauth` | Qwen Portal | `https://portal.qwen.ai/v1` | `QWEN_API_KEY` | none: set `default_model` | native | yes |
| `commandcode` | Command Code | `https://api.commandcode.ai/provider/v1` | `COMMANDCODE_API_KEY` | none: set `default_model` | native | yes |
| `router` | Ramp Router | `https://api.router.com/v1` | `RAMP_ROUTER_API_KEY`, `ROUTER_API_KEY` | none: set `default_model` | native | yes |
| `meta-ai` | Meta AI | `https://api.meta.ai/v1` | `META_API_KEY`, `META_MODEL_API_KEY` | none: set `default_model` | native | yes |

A model's context window comes from the provider's listing, then from the
window of its model family (`family_context_window`), then from the model
catalog below. `meta-ai` and `router` speak the Responses API. `nous` and
`qwen-oauth` take an API key here; signing in with those accounts is a
subscription sign-in (`docs/AUTH.md`).

### Microsoft Foundry

`llm_provider = "azure-foundry"` talks to the OpenAI-compatible endpoint of a
Foundry resource: set `[provider] base_url` (or `AZURE_FOUNDRY_BASE_URL`), for
example `https://<resource>.services.ai.azure.com/openai/v1`, the deployment
as `default_model`, and the key in `AZURE_FOUNDRY_API_KEY` (sent in the
`api-key` header). `azure-openai` stays the adapter for classic Azure OpenAI
deployments.

### OpenRouter response cache and coding-score floor

`[provider.openrouter] response_cache = true` (with `response_cache_ttl`, 1 to
86400 seconds) asks OpenRouter to answer an identical request from its cache;
`min_coding_score` (0 to 1) sets the floor of its code router
(`openrouter/pareto-code`). Both are unset by default.

### Your own providers

`[providers.NAME]` adds a provider selected by name, as `llm_provider`, as
`NAME:MODEL` in `[models]`, `/model` and `/moa`, or in a `[[fallback]]` entry:

```toml
llm_provider = "corp"

[providers.corp]
kind = "openai-compatible"           # any built-in provider; empty is openai-compatible
base_url = "https://llm.corp.example/v1"
api_key_env = "CORP_LLM_KEY"         # else the key `starlings auth add corp` stored
model = "corp-large"
# api = "responses"
headers = { "x-team" = "search" }
extra_body = { metadata = { app = "starlings" } }
capabilities = { context_window = 262144, vision = true }
```

### Request extras, service tiers and the Responses API

These `[provider]` keys apply to the configured provider:

- `headers`: extra headers on every request.
- `extra_body`: extra fields on every request body of OpenAI-compatible
  providers; they never replace `messages`, `tools` or `model`.
- `service_tier`: `priority`, `flex`, `default` or `auto` for OpenAI and
  compatible services (sent as `service_tier`); `fast` for Anthropic models
  that have a fast mode. `/fast [on|off|TIER] [--save]` changes it in a
  conversation (no word toggles it).
- `api = "responses"`: use the Responses API instead of chat completions
  (`openai`, the presets and `openai-compatible`). `xai`, `meta-ai` and
  `router` use it by default; `api = "chat"` keeps chat completions.
- `reasoning_effort`: `minimal`, `low`, `medium`, `high`, `xhigh` or `max`; a
  level a model lacks becomes the nearest one it has. `--reasoning LEVEL`
  sets it for one run (`ultra` is `max`; `none` is `minimal` with thinking
  off).

### Reasoning shown apart from the answer

Reasoning text a provider streams is shown apart from the answer: Anthropic
thinking (summarized thinking is asked for when the model thinks, for example
with `[provider] thinking = "adaptive"`; `[provider] show_thinking = false`
asks for none), OpenAI and Responses reasoning summaries (asked for when a
reasoning effort is set), Gemini thought summaries (asked for on Gemini 2.5
and later), `reasoning_content` or `reasoning` of chat-completions services
(DeepSeek, vLLM, OpenRouter and others), Ollama's `thinking` and Bedrock's
reasoning content. It reaches clients as `reasoning` turn items, a paragraph
at a time; `/reasoning show|hide|full` sets how much the chat shows, and the
line REPL shows the first line of each. It never counts as answer text, and a
retry or failover after reasoning alone is still allowed. Live-tested on 2026-12-09 with
claude-haiku-5-5 (adaptive thinking, high effort): one turn gave one
`reasoning` item (266 characters) before the answer, in about 7.6 s.

### An external ACP agent as the model

`llm_provider = "acp-agent"` with `[provider] acp_command = ["agent",
"--acp"]` starts an agent that speaks the Agent Client Protocol on its
standard streams for each request and sends the conversation as one prompt.
That agent decides its own tool use outside this runtime's checks, so its
permission requests are refused unless `[provider] acp_permission = "allow"`,
and no file or terminal capability is offered to it.

### Rate limits and account usage

The rate-limit headers of every reply (`x-ratelimit-*`, `anthropic-ratelimit-*`)
are kept per provider in `<data_dir>/rate_limits.json`. `starlings usage
[--provider ID] [--json]` shows them, with the account credit or balance for
providers that publish an account endpoint (OpenRouter, DeepSeek).

### Model catalog

`[model_catalog]` fills in the context window, output limit and list price of
a model that neither a built-in hint nor the provider's listing describes:

```toml
[model_catalog]
enabled = true
url = "https://models.dev/api.json"   # or a mirror in that format
ttl_hours = 24

[model_catalog.overrides."corp-large"]
context_window = 262144
input_price = 1.0                     # USD per million tokens
output_price = 4.0
```

The catalog is downloaded by `starlings models --refresh`, and by `starlings
models` when the copy is older than `ttl_hours`; never when a session starts.
`/cost` uses its prices for models without a built-in one.

### Local model files

`starlings local hardware` reports memory and graphics memory and the largest
model file that fits; `starlings local download REPO [FILE]` downloads a GGUF
file from the hub (`[local_models] hub_url`); `starlings local run NAME` serves
it with `[local_models] server_command` (`llama-server` by default) on
`[local_models] port`, for the `llamacpp` provider.

### Fallback chains

`starlings fallback list|add|remove|clear|check [--live]` edits and checks the
chain below without opening the file (`--live` makes one short, billed call to
each entry).

`[[fallback]]` entries are tried in order when the provider before them fails
with a rate limit, a server error (5xx), a timeout or a dropped connection,
after that provider's own retries. An entry names a provider (any
`llm_provider` value, the configured one included, to fall back to another of
its models), a model (the provider's default when omitted) and, for providers
that take one, a `base_url`; its key comes from the usual places. A permanent
error (a bad request, a rejected key, a content filter) is not retried on the
same provider but still moves down the chain, and a reply that already
started streaming is never sent again.

```toml
llm_provider = "anthropic"
default_model = "claude-opus-5-5"

[[fallback]]
provider = "anthropic"
model = "claude-haiku-5-5"

[[fallback]]
provider = "openrouter"
model = "anthropic/claude-sonnet-4.5"
```

Entries are registered as providers `fallback-1`, `fallback-2`, ...; the run
receipt names the provider and model that answered (`provider_id`,
`model_id`) and lists every provider passed over with its error
(`provider_failovers`). A local primary still fails over to a cloud entry only
with `[provider_routing.<id>] allow_local_to_cloud = true`, and a fallback is
skipped when it lacks what the request needs (native tools, vision). Replay
state another provider wrote (signed thinking blocks) is dropped for the
fallback, as that provider would drop it. `starlings doctor` reports each entry
and whether it can be set up.

Measured on the build box (c7i.8xlarge) against local mock servers: moving
past a 429, a 503 or a refused connection took 1 to 2 ms at the connector; past
a provider that did not answer, the request's own deadline (300 ms in the
test). A whole agent turn whose primary answered 503 was served by the
fallback in 18 ms, receipt included: within one turn the connector makes one
attempt per provider in the chain, and the executor's retry rounds wrap the
whole chain. Per request, the OpenAI-compatible adapter adds about 60 to 180
µs over a bare HTTP client sending the same body to the same local server
(bare 444 to 584 µs, adapter 503 to 765 µs, connector 609 to 806 µs, means of
200 requests in two runs; `adapter_overhead_per_request_is_measured`).

### Credential pools

Several keys of one provider are used as one provider. The configured key
comes first; `[provider] api_key_envs` names variables that hold the others:

```toml
[provider]
api_key_envs = ["OPENAI_API_KEY_2", "OPENAI_API_KEY_3"]
```

With the default strategy, requests go to the first key that is not cooling down, so a prompt cache tied
to the account stays warm. A key that answers 429 cools down for the
retry-after it gave (a minute without one) and the same request is sent at
once with the next key; a key that is rejected (401), or whose account has no
credit (402), cools down for an hour. When every key is cooling down the rate
limit comes back with the shortest retry-after. All keys reach the same
endpoint and model under the same provider id, so budgets, receipts and the
gate see one provider. `starlings auth add PROVIDER --label NAME` stores a
further key in the credential store (never in the configuration); stored keys
follow the `api_key_envs` ones, in the order `starlings auth priority` sets.
`[provider] pool_strategy` picks the key a request starts with: `fill_first`
(the default, above), `round_robin`, `random` or `least_used`. `starlings
doctor` reports how many keys are set.

### Per-task models

`[models]` sets a model for each kind of background or delegated work. A value
is a model of the configured provider, or `PROVIDER:MODEL` for another one:

```toml
[models]
auxiliary = "claude-haiku-5-5"        # memory and skill reviews, triage, budget-stop summaries
compaction = "claude-haiku-5-5"       # context compaction summaries
subagent = "groq:llama-3.3-70b-versatile"  # sub-agents whose spawn names no provider
flock_lead = "anthropic:claude-opus-5-5"   # starlings flock run (flags still win)
flock_follower = "local:qwen3:8b"
```

More tasks take their own model; each falls back to `auxiliary`, then to the
main model:

| Key | What it serves |
|---|---|
| `review` | background memory and skill reviews |
| `title` | conversation titles (`[sessions] auto_title`) |
| `approval` | the screen of `[approvals] mode = "smart"` |
| `triage` | the orchestrator's choice of mode |
| `verifier` | the orchestrator's independent verifier (unless `[orchestrator.verifier] provider` names one) |
| `mcp` | MCP servers' sampling requests that name no provider |
| `vision` | describes the user's images when the main model has no vision (the description is sent instead, once per image set) |
| `moa_reference` | `/moa` reference models when no preset is configured (comma-separated) |
| `moa_aggregator` | the aggregator of `/moa` presets that name none |

Each is registered under its task name and goes through the same admission, budgets, receipts and gate as the main
model; a model that cannot be set up leaves its task on the main model, with a
warning. In a session, `/model --for TASK` shows a task's model and `/model
--for TASK MODEL [--save]` changes it for agents started afterwards (`default`
clears it); the flock roles are always written to the configuration, since
they take effect in the next `starlings flock run`.

### OpenRouter routing

`[provider.openrouter]` is sent with every OpenRouter request as its `provider`
preferences and `models` list:

```toml
[provider.openrouter]
order = ["anthropic", "amazon-bedrock"]   # upstream providers to try first
allow_fallbacks = false                   # only those
sort = "throughput"                       # or price, latency
data_collection = "deny"                  # skip providers that store prompts
only = []                                 # also: ignore = [...], require_parameters = true
models = ["openai/gpt-5"]                 # tried when the configured model fails
```

The answering model is the one OpenRouter reports, and it is what the receipt
records.

`[provider] base_url` takes precedence over the environment variable, which
takes precedence over the default. It also replaces the address of the
`anthropic`, `openai` and `gemini` adapters (a gateway or proxy in front of
them). The other providers (`azure-openai`, `groq`, `deepseek`, `huggingface`,
`on-device`) are configured as before.

### Setting a provider up

`starlings setup` writes these settings: it offers the providers whose key is
in the environment and the local servers that answer (Ollama on 11434, LM
Studio on 1234, vLLM on 8000, llama.cpp on 8080, or the addresses in
`OLLAMA_HOST`, `LMSTUDIO_BASE_URL`, `VLLM_BASE_URL`, `LLAMACPP_BASE_URL`)
first, takes the key, lists the provider's models, makes one test call and
changes only the `llm_provider`, `default_model` and `[provider] base_url`
lines of the configuration. A typed key goes to the operating system's
credential store (service `com.starlings.desktop.provider`, account = the
provider id, shared with the desktop app), or to the owner-only
`credentials.json` beside the configuration where there is no store, or when
`STARLINGS_CREDENTIAL_STORE=file`. At run time a key comes from
`[api_keys]`, then the variable named by `api_key_env`, then the provider's
variable, then that store. `starlings model` changes the model, `/model
[PROVIDER:]MODEL [--save]` changes it for the rest of a session, and
`starlings doctor` checks the result. With no configuration file and no
terminal, `starlings` uses the first hosted provider whose key is in the
environment (Anthropic, OpenAI, OpenRouter, Gemini, Groq, DeepSeek, Hugging
Face, Azure OpenAI with its endpoint), with `STARLINGS_MODEL` or the
provider's default model. There is no built-in default provider.

```toml
llm_provider = "glyd"
default_model = "Qwen/Qwen3.5-9B:linnet"

[provider]
# base_url = "http://127.0.0.1:8001/v1"   # if the server reported another port
# api_key_env = "MY_GATEWAY_KEY"           # name of the variable, never the key
tool_mode = "auto"                         # auto | native | json-schema | prompt
max_offered_tools = 25                     # 0 = no limit
context_bytes_per_token = 3                # 1..8; see "The context window is used"
# core_tools = ["read_file", "write_file", "edit_file", "run_command"]

[provider.capabilities]                    # every key optional; these always win
# context_window = 8192
# max_output_tokens = 2048
# tool_calls = false
# json_schema_output = true
# forced_tool_choice = false
# vision = false
# reasoning_content = true
# prompt_caching = true                   # send explicit cache breakpoints
# reasoning_effort = "reasoning"          # none | reasoning_effort | reasoning | native
```

When the `glyd` preset cannot connect, the error is, for example:

```text
the local Glyd server is not running at http://127.0.0.1:8000/v1. Start it with
`glyd serve <MODEL>` (for example `glyd serve Qwen/Qwen3.5-9B:linnet`). It listens
on 127.0.0.1:8000, or the next free port up to 8020 when 8000 is busy; if it
reports another port, set `base_url` under `[provider]`
```

The address and command come from Glyd's own API notes. The message is only
used when the connection is refused; an HTTP error from a running server is
reported as that error.

### How capabilities are discovered and overridden

Capabilities are tracked per model (`ModelInfo { id, context_window,
capabilities, source }`), not only per adapter. The effective value of each
field is the first of:

1. **Configured**: a key under `[provider.capabilities]`. The kernel applies
   these to every adapter, including ones with no discovery.
2. **Discovered**: what the provider's model listing reports.
3. **Default**: what the adapter assumes for its API family.

`source` records which layer supplied the model's values (`configured`,
`discovered` or `default`). Discovery runs when an agent's session is opened
(an OpenAI-compatible adapter keeps the first successful listing for later
sessions; `starlings models` always asks again), is bounded to five seconds,
and is never fatal: a missing, failing, slow or
malformed listing falls back to configured and default values and is logged.

| Endpoint | Request | Context window read from | Other fields read |
|---|---|---|---|
| vLLM | `GET {base}/models` | `max_model_len` | |
| Glyd | `GET {base}/models` | `max_model_len` | |
| llama.cpp | `GET {base}/models`, then `GET /props` | `/props` `default_generation_settings.n_ctx` (the running context); else `meta.n_ctx_train` (the training window) | |
| OpenRouter | `GET {base}/models` | `context_length`, else `top_provider.context_length` | `top_provider.max_completion_tokens`; `supported_parameters` (`tools`, `structured_outputs`, `reasoning`, `reasoning_effort`); `architecture.input_modalities` (`image`); `pricing.input_cache_write` above zero (explicit prompt caching) |
| Other gateways | `GET {base}/models` | `context_window`, `max_context_length`, `n_ctx` | `max_output_tokens`, `max_completion_tokens`, `capabilities` |
| Ollama | `GET /api/tags`, then `POST /api/show` per model (first 32, plus the configured one) | the Modelfile's `num_ctx` parameter; else `model_info."<arch>.context_length"` | `capabilities` (`tools`, `vision`, `thinking`) |

The listing may be an OpenAI envelope (`{"data": [...]}`), `{"models": [...]}`
or a bare array; numbers may be JSON numbers or decimal strings. A model the
server does not list (an alias, or a path) is still described, from configured
and default values.

Ollama caveat: when no `num_ctx` is set in the Modelfile, the discovered value
is the most the model can take, while the runner loads it with its own smaller
default. Set `context_window` under `[provider.capabilities]` to make both
sides agree: Starlings then sends that value as `num_ctx` on every request and
budgets against it.

`starlings models` prints what the configured provider reports, without
booting a kernel:

```text
$ starlings models
Provider: Glyd (glyd)
Model:    Qwen/Qwen3.5-9B:linnet
Tools:    native tier

  MODEL                     CONTEXT   OUTPUT  TOOLS  SCHEMA  VISION  REASONING  SOURCE
* Qwen/Qwen3.5-9B:linnet       4096        -  yes    yes     no      yes        discovered
```

`--json` prints the same listing as JSON, and `--config <file>` reads another
configuration file. If discovery fails the command still succeeds, shows the
configured model with configured and default values, and says why discovery
failed. (The sample above is the format produced against a mock listing.)

### Model listing

| Adapter | Listing | `model_discovery` |
|---|---|---|
| OpenAI, Groq, DeepSeek, vLLM, OpenAI-compatible and its presets | `GET {base}/models` (bearer key when set) | yes |
| Hugging Face chat router | `GET {base}/models` | yes; the legacy text-generation API has no listing |
| Gemini | `GET {base}/v1beta/models`, paged by `nextPageToken`; only models that serve `generateContent`, `models/` stripped | yes |
| Anthropic | `GET {base}/models` ([Models API](https://docs.anthropic.com/en/api/models-list)), paged by `has_more` / `last_id` | yes |
| Ollama | `GET /api/tags`, then `POST /api/show` | yes |
| Azure OpenAI | none for deployments (the adapter calls one deployment) | no |
| Candle/GGUF | none (a local model file) | no |

An adapter without a listing returns the typed `ConnectorError::Unsupported`;
any other error means the listing was tried and failed. Listings are bounded:
five seconds, an 8 MiB body, 16 pages and 2,048 models, and redirects are not
followed, so a key sent in a header never reaches another origin. A failed
HTTP status keeps the shared bounded (8 KiB), redacted diagnostic; a body that
is too large or not JSON fails with fixed text and is never echoed. The cloud
adapters list only on request; opening a session does not wait on a listing.

Operators can ask a running server for a registered provider's listing:

```bash
starlingsctl --addr 127.0.0.1:7777 --token "$SYSTEM_TOKEN" models openai
```

`ListProviderModels` (`KernelClient::list_provider_models`) needs the system
token because it spends the provider's credential; a provider without a
listing answers with a typed error, not an empty list.

### The context window is used

By default (`budgets.max_context_tokens = 0`) each agent's context budget is
sized from this window; see [CONTEXT_PRESSURE.md](CONTEXT_PRESSURE.md). When
a budget set there does not fit in the model's known window, it is clamped. The executor's
existing paging (`compact_to_token_budget`) then evicts old turns itself,
instead of the server silently truncating the prompt or refusing it. The clamp
is logged as a warning and recorded in the agent's activity log as
`context_budget_clamped` with the model, window, configured budget, resulting
budget, conversion ratio and source. An unknown window changes nothing.

The clamped budget is computed in two steps:

1. Prompt tokens = window minus the completion allowance
   (32,000, or the model's output maximum when that is smaller; at most
   half the window).
2. Budget = prompt tokens x `context_bytes_per_token` (default 3).

The second step exists because the executor does not tokenize. It measures a
prompt by its serialized bytes and counts every byte as one token, which is a
safe upper bound but roughly three to four times the real count for English,
code and JSON. `context_bytes_per_token` is the assumed average used to
express a window given in tokens in that unit:

| `context_bytes_per_token` | Effect |
|---|---|
| `1` | The prompt can never overrun the window, but only about a quarter of it is used |
| `3` (default) | Ordinary text fits; unusually dense text (long runs of digits or hex, base64, some non-Latin scripts) can exceed the window and is then truncated or refused by the server, as it was before clamping existed |
| up to `8` | For tokenizers known to average more bytes per token |

The ratio is an assumption, not a measurement, and has not been calibrated
against any live model in this change.

If the offered tool definitions alone do not fit the clamped budget, the turn
fails before any provider request with a `context pressure` error rather than
sending a prompt the model cannot hold. The default tool set matters here: the
25 definitions offered by default serialize to about 9.6 kB, and the ten
default `core_tools` to about 4 kB. With the default ratio and completion
allowance that needs a window of roughly 8k tokens for the full offer and 4k
for the core set, before any conversation. For a small local model, lower
`max_offered_tools`, lower `budgets.max_output_tokens_per_request`, raise the
server's context, or use a narrower permission profile.

### Three tool-calling tiers

| Tier | Used when (`tool_mode = "auto"`) | What is sent | How calls come back |
|---|---|---|---|
| `native` | the model reports `tool_calls` | native tool definitions | structured `tool_calls` |
| `json-schema` | no native tools, but `json_schema_output` | no native definitions; a system message listing the tools; `response_format: {"type": "json_schema", ...}` (Ollama: `format`) holding the reply to one flat envelope (see below) | `{"action": "final", ..., "final": "..."}` becomes the answer; `{"action": "tool", "tool": "...", "arguments": {...}}` becomes one ordinary tool call |
| `prompt` | neither | no native definitions; a system message describing the plaintext call form | fenced or bare JSON recovered from the reply text |

`tool_mode` forces a tier (`native`, `json-schema`, `prompt`). Whatever the
tier, every call goes through the same syscall gate; a tier changes how a call
is written, never what an agent may do. In the `json-schema` tier each reply
carries at most one call, and earlier calls and results are replayed to the model as plain text
because such a model has no tool roles in its chat template. Replies in
this tier are not streamed token by token: the decoded answer is published
once. If a server ignores the schema and returns ordinary text, the text is
treated as the answer and plaintext recovery still applies.

The `json-schema` envelope is one object with four required fields and
`additionalProperties: false`, and no top-level `anyOf`, so strict schema
validators accept it and no tool's optional parameters count against their
limits:

```json
{"action": "tool" | "final", "tool": "<one of the offered names>" | null,
 "arguments": {...} | null, "final": "<answer>" | null}
```

Nullable fields are written as `anyOf: [<type>, {"type": "null"}]`. After
decoding, the arguments are checked against the chosen tool's parameter
schema (required properties, unknown properties when the tool forbids them,
property types and enums); a call that does not fit is not run and the model
is told what was wrong through the malformed-call recovery. Some endpoints
silently close every open object in a reply schema, so the model can only
send `"arguments": {}`. When a reply calls a tool that has required
parameters with empty arguments, the router asks once more in the strict
dialect, where `arguments` is a string holding the JSON object, and keeps
that dialect for the provider and model. Observed in the live re-run
(`docs/LIVE_ACCEPTANCE.md`): the Anthropic-family upstreams on OpenRouter
need the strict dialect; the qwen upstreams fill the open object and leave
the string empty.

`provider_routing.<id>.tool_incompatible_primary = "reject"` still refuses a
primary without native tools before any request. Failover backups must
implement native tools; fallback tiers apply to the primary only.

Turn usage counts the tier that served each provider call:
`native_tool_requests`, `json_schema_tool_requests`, `prompt_tool_requests`
(zero fields are omitted). The fallback tiers also count in
`degraded_requests`, and the `provider_tool_degradation` audit record names
the tier.

### Reasoning content

Reasoning is never shown to the user and never a source of tool calls:

- A separate `reasoning_content` field (whole or streamed) is not read.
- Leading `<think>…</think>` blocks in the reply text are removed, as is text
  up to a lone `</think>` when the chat template opened the block in the
  prompt. A block that is never closed leaves no visible answer.
- Plaintext tool calls are recovered only from the text after the reasoning.
  A call written only inside it is not executed.
- Streamed deltas pass through the same filter, so a leading block is not
  published. The lone-`</think>` form cannot be recognised until the marker
  arrives, so in that case the reasoning has already been streamed and only
  the final response is cleaned.

Replies that carry provider replay metadata (Anthropic, Gemini) are left
untouched; those adapters handle their own signed thinking.

### Prompt caching and reasoning effort

Both are capabilities of the serving model, not of a vendor. The connector
resolves every request against the model that serves it (after failover,
with `[provider.capabilities]` applied) and drops what the model does not
support, with a debug log; adapters only choose the wire form.

| Capability | Values | Default by adapter | OpenRouter discovery |
|---|---|---|---|
| `prompt_caching` | `true` / `false` | Anthropic `true`; others `false` | `pricing.input_cache_write` above zero |
| `reasoning_effort` | `none`, `reasoning_effort` (top-level string), `reasoning` (`{"effort": ...}` object), `native` | Anthropic `native` (`output_config.effort`); others `none` | `supported_parameters` has `reasoning` (object form, preferred) or `reasoning_effort` |

**Prompt caching.** The prompt is ordered so its prefix is stable: tool
definitions in name order (the registry's own order differs from process to
process, which defeated caching across runs), then the system prompt with the
project instructions, then the conversation. When the model reports explicit
caching and `[provider] prompt_caching` is on (the default), breakpoints are
sent: the Anthropic Messages adapter marks the last tool, the first system
block and the last block of the latest user message with
`cache_control: {"type": "ephemeral"}`; the OpenAI-compatible adapter marks
the first system message and the latest user message as text parts with
`cache_control`, the form OpenRouter passes to models with explicit caching.
Models that cache automatically need no breakpoints and are not sent any;
their cache reads are still counted.

Cache reads are `LlmUsage.cached_tokens` and cache writes
`LlmUsage.cache_write_tokens`, both part of the input tokens. They are read
from `prompt_tokens_details.cached_tokens` and
`prompt_tokens_details.cache_write_tokens` (or `cache_creation_input_tokens`)
on chat completions, and from `cache_read_input_tokens` and
`cache_creation_input_tokens` on Anthropic Messages, where `input_tokens`
excludes both and the total is their sum. Run receipts carry both
(`usage.cached_tokens`, `usage.cache_write_tokens`); Prometheus exports
`starlings_prompt_input_tokens_total`,
`starlings_prompt_cache_read_tokens_total`,
`starlings_prompt_cache_write_tokens_total` and the hit ratio
`starlings_prompt_cache_hit_ratio`; `/usage` in the terminal client prints
the totals, and `RUST_LOG=starlings::usage=debug` logs them per turn. The
`usage_log` table keeps cache reads only; writes are not persisted there.

**Reasoning effort.** `low`, `medium` or `high`; unset means the provider's
default. Set it for every agent with `[provider] reasoning_effort = "low"`,
per run with `starlings --reasoning-effort high`, or per agent with
`AgentKernelImpl::set_agent_reasoning_effort` (sub-agents inherit their
parent's). It is sent only to a model that reports a setting.

```toml
[provider]
prompt_caching = true        # default; false sends no breakpoints
reasoning_effort = "medium"  # low | medium | high; omit for the provider default
# max_output_tokens = 32000  # output limit per request; omit for the default below
# thinking = "adaptive"      # off | adaptive; omit for the model's default
```

**Output limit.** The output-token allowance of one request is, in order:

1. `[provider] max_output_tokens`, when set;
2. `[budgets] max_output_tokens_per_request`, when set (its default, 0, sets
   none);
3. the model's output maximum, when it is known (the documented maximum of a
   Claude model, a discovered value, or `[provider.capabilities]
   max_output_tokens`);
4. 4096 for a model whose maximum is not known. Set one of the keys above,
   or the capability, to give such a model more.

A request asks for the whole allowance when its prompt leaves room for it
in the context window, and for less (never under 32,000, or the allowance
when that is smaller) as the prompt grows. It is never above a known model maximum (128,000 for Claude Opus 4.6 and
later, Sonnet 4.6 and later, Haiku 5.5, Fable and Mythos; 64,000 for Haiku
4.5, Sonnet 4.5 and Opus 4.5; 4096 for older Claude models). The kernel
reserves this allowance for every request, and thinking counts toward it.
A reply longer than 16,000 tokens outlives common HTTP timeouts unless it is
streamed: turns are streamed, and the Anthropic adapter streams any other
request above 16,000. Claude on Amazon Bedrock is not streamed, so its known
maximum is 16,000. To keep an earlier limit, set `max_output_tokens = 4096`
(or `32000`). One reply is held to 8 MiB for replay, which a reply of a
model's maximum length stays inside. A request has no deadline of its own
(`[budgets] max_request_seconds` sets one): a reply that keeps arriving is
never cut, and a connection that delivers nothing for ten minutes is dropped
and retried.

**A reply cut off at the output limit** (finish reason `max_tokens` or
`length`) is a normal end of a reply, for every provider:

- A tool call the limit cut off is never executed. It is answered with a
  tool result that says so and asks for smaller steps (a large file written
  in parts, or an edit instead of a rewrite); complete calls earlier in the
  same reply run.
- A reply the limit left with neither text nor a complete call (thinking
  used the allowance) is handed back to the model with the same advice.
- This happens at most 3 times in a turn. After that the turn ends as a
  completed turn whose text says that the work is not finished.
- A plain answer that was cut off is kept, with a closing line that says so.
- Each cut-off reply is counted in the turn's usage and receipt
  (`output_limit_stops`).

**Thinking (Anthropic).** Without `thinking` no `thinking` field is sent.

- `thinking = "adaptive"` sends `{"type": "adaptive"}`: the model decides
  when and how much to think, and `reasoning_effort` sets the depth. A token
  budget is never sent (current models reject it), so the setting is left
  out for a model that thinks only with a budget (Haiku 4.5, Sonnet 4.5,
  Opus 4.5 and older). Claude Haiku 5.5, Opus 5 and later, Sonnet 5 and
  later, Fable and Mythos already think adaptively when the field is absent;
  Opus 4.6 to 4.8 and Sonnet 4.6 think only when asked.
- `thinking = "off"` sends `{"type": "disabled"}`, and thinking blocks from
  earlier turns are not sent back. Claude Opus 5.5, Sonnet 5.5, Fable and
  Mythos reject it: there the setting is left out with a warning, and
  `reasoning_effort = "low"` is the way to less thinking.
- `reasoning_effort` is sent as `output_config.effort`. The default when
  unset is the model's own: `medium` on Claude Haiku 5.5 and Opus 5.5, `high`
  on the others. Haiku 4.5, Sonnet 4.5 and older models reject the setting:
  leave it unset for them, or set `[provider.capabilities] reasoning_effort =
  "none"`.
- Thinking blocks a model returns are sent back unchanged with the tool
  results of the same conversation.

### Response differences the shared parser accepts

OpenAI-shaped adapters share one parser. It accepts `function.arguments` as a
JSON object as well as a string, synthesises an identifier for a tool call
that has none (or an empty one), accepts a missing `type`, accepts `content`
as a list of text parts, and reports `finish_reason` as `tool_calls` whenever
calls are present, even if the server said `stop`. Arguments that are neither
a string nor an object are flagged on the call and reported back to the model
by the executor. A call with no arguments field at all is still a protocol
error. The Ollama adapter follows the same rules.

### Soft limit on offered tools

When an agent has more tools than `max_offered_tools` (default 25 through the
CLI, server and desktop app), the tools named in `core_tools` are kept, remaining slots are
filled in registry order, and the rest are listed by name only in a short
system note. The model can still request a listed tool with the plaintext call
form; the call is recovered and authorised like any other. Context budgeting
counts only the offered definitions. Loading a hidden tool's schema on demand
is not implemented.

## Native streaming conformance

Azure/OpenAI/Groq/DeepSeek/vLLM and Hugging Face chat mode use one bounded byte-safe SSE reader with
ordered native call assembly, usage, cancellation/backpressure and partial-output
retry suppression. Keyless conformance covers nine providers and both Hugging Face modes and remains distinct from live
provider qualification. See issue #351 and the hosted streaming fixtures.

## Shared runtime contract

### Errors and diagnostics

Provider HTTP failures map to typed authentication, authorization, rate-limit,
service-unavailable, invalid-request, content-filter, and timeout errors.
Rate-limit errors preserve a bounded `Retry-After`; common request-ID headers
are retained up to 256 bytes. Diagnostic bodies are read through an 8 KiB
ceiling, structured credential/prompt fields are redacted recursively, and
unstructured bodies fail closed to a generic message. Tests cover retry
classification, content-filter handling, oversized usage counters, and secret
redaction.

### Native streaming conformance

Azure OpenAI, OpenAI, Groq, DeepSeek, vLLM and Hugging Face chat mode use one SSE reader. Anthropic Messages and Gemini streamGenerateContent share its byte framing, wire ceilings, cancellation and bounded event sink through their typed decoders. It retains
UTF-8 across HTTP chunks, accepts SSE line endings and comments, reassembles
parallel function arguments by index, and preserves final prompt, completion
and cached usage (including DeepSeek cache-hit fields). The entire response,
including comments and incomplete events, is capped at 128 MiB, a memory
bound that a reply of a model's maximum length stays well inside. Tool-call
identities are bounded and calls past 16,384 in one reply are dropped;
malformed arguments, sparse indexes and duplicate identities fail before any
tool execution. A truncated stream is an error.

The reusable fixture checks all nine network adapters and both Hugging Face modes
independently of their capability flags: nine native modes publish multiple text
deltas; completion-only modes publish one completed delta. Concatenated text must equal the terminal
response. A paused chunked HTTP fixture proves delivery before completion and
split UTF-8 handling. Cancellation and deadlines cover channel backpressure;
visible-output failures suppress connector retry and failover. These tests run
in `provider-streaming.yml` and the platform/workspace CI suites without keys,
model downloads or live requests. They qualify the protocol implementation;
real provider evidence remains **Not run**.

### Anthropic and Gemini typed streams

Anthropic accumulates text, JSON tool fragments, cumulative output usage and
signed thinking blocks. Native calls become available only after the message
stops and all blocks close; fragments never execute. Its history compiler pairs
parallel tool results and replays complete signed blocks through later turns.

Gemini uses `streamGenerateContent?alt=sse` with `x-goog-api-key` in the header.
It preserves every streamed Content entry and exact part ordering, including a
late signature on empty text. Thought text is retained privately rather than
published as a text delta. The opaque replay payload retains chunk-part counts
and is capped at 256 KiB, 2048 chunks and 4096 parts; each chunk is at most 64
parts and terminal native calls are limited to 64. Schema/min-reader 12 prevents
older adapters from flattening even short signed histories. Usage includes
thought tokens; a blocking final finish reason returns a typed filter error.

Both protocols share the 128 MiB wire ceiling and enforce a 16 MiB event ceiling.
Clean EOF after complete text events can return that text with no finish reason.
EOF within a wire event, unfinished tool calls, transport failures, malformed
JSON and oversized replay state fail. Visible failures retain retry/failover
suppression; cancellation and deadlines cover event-sink backpressure.

These rules follow the [Anthropic streaming contract](https://platform.claude.com/docs/en/build-with-claude/streaming)
and [Gemini GenerateContent signature contract](https://ai.google.dev/gemini-api/docs/generate-content/thought-signatures).
The [official SDK history accumulator](https://github.com/googleapis/python-genai/blob/main/google/genai/chats.py)
retains streamed model Content entries separately. Keyless CI fixtures qualify
this implementation; protected real-service qualification remains **Not run**.

### Retry, circuit breaking, and failover

The production executor owns bounded transient retry rounds and backoff. Inside
one round, the resilient connector owns at most one fresh attempt per compatible
provider in the ordered failover chain. This avoids stacked retry loops while
still producing actual provider/model/attempt attribution. Each round durably
reserves its worst-case failover request/token count before provider I/O and
reconciles the exact attempts after success, failure, or cancellation. A later
retry round requires a new durable admission.

A tool-incompatible primary uses an explicit policy. The compatibility default
is `degraded-shim`: native definitions are omitted, the same declarations are
offered through a fallback tier (JSON-schema constrained output where the model
supports it, otherwise a plaintext tool protocol; see
[Three tool-calling tiers](#three-tool-calling-tiers)), and every recovered call
still passes the normal gate. The connector warns and records provider/model/dropped-definition
count once per logical session in the agent's bounded activity log. Turn usage
reports `degraded_requests`, `dropped_native_tool_definitions` and
`shim_recovered_tool_calls`; zero fields are omitted for older wire/checkpoint
compatibility. Audit retention remains the normal bounded observability policy.

An operator can require native support at boot:

```toml
[provider_routing.huggingface]
tool_incompatible_primary = "reject"
```

`reject` returns `ToolIncompatiblePrimary` before provider request or failover I/O;
it is permanent on the wire. Empty tool sets are accepted, and native primaries
produce no degradation event. Provider views expose this routing policy. The
rendered protocol's serialized bytes and native declarations are alternative
representations. Context/token admission reserves their maximum with the prompt,
so failover is covered without charging both representations. This is fixture-tested behavior;
real model quality remains not run.

Failover is compatibility-checked before any backup receives a prompt:

- a request carrying native tools never routes to an adapter without tool
  support;
- local prompts do not route to a cloud provider unless an operator explicitly
  enables it;
- a required processing region rejects adapters that do not declare that
  region;
- cancellation and content-filter decisions stop the whole chain.

Regression tests prove cancellation starts no backup request, incompatible tool
failover is skipped, local-to-cloud routing is denied by default, one half-open
circuit probe is admitted, and successful backup attribution records the
actual provider/model and exact attempt count.

Provider HTTP requests themselves remain at-least-once across a transient
network failure: a retry can repeat a request when the service processed it but
the response was lost. Tool side effects are not executed until a successful
model response reaches the governed executor. Executor retries are disabled for
sessions that explicitly declare their own retry loop.

### Usage and pricing

The executor prices the provider and concrete model that actually served the
successful response, including failover. Provider-reported input, output, and
cached usage stays distinct from conservative admission estimates. Missing
provider usage is explicitly marked as estimated; the runtime does not invent a
vendor invoice.

## Hugging Face endpoint selection

Checked **2026-10-08**: the official [chat-completion API](https://huggingface.co/docs/inference-providers/en/tasks/chat-completion)
documents router tools, token usage and SSE. The [function-calling guide](https://huggingface.co/docs/inference-providers/en/guides/function-calling)
requires a compatible provider/model pair; streaming availability also varies.
The [supported-model table](https://huggingface.co/inference/models) lists
`Qwen/Qwen3.5-9B` with tool support on DeepInfra, Together and OVHcloud. The
adapter's older default, `meta-llama/Llama-3.1-8B-Instruct`, is listed with tools
on DeepInfra and without tools on Novita/Nscale. Provider mappings alone do not
establish function support. These are upstream declarations, not a live Starlings test.

Select chat mode explicitly and pin the provider:

```toml
llm_provider = "huggingface"
default_model = "Qwen/Qwen3.5-9B:deepinfra"
huggingface_api_mode = "chat-completions"
# Optional compatible gateway override; default is https://router.huggingface.co/v1.
# huggingface_base_url = "https://gateway.example/v1"
```

Credentials retain the existing configured key or `HUGGINGFACE_API_KEY` /
`HF_API_KEY` sources. Chat mode uses shared OpenAI-shaped request/response code
and the bounded SSE reader; it preserves native call IDs and tool-result turns.
Malformed calls fail the entire response before execution. Unsupported
model/provider requests surface typed upstream errors; there is no automatic
switch to the completion endpoint or hidden tool removal.

Omitting the mode keeps `text-generation`. Direct native tool requests now
return `ToolIncompatiblePrimary` before HTTP. The normal kernel path retains
the default governed plaintext shim, a once-per-session degradation audit and
turn counters. Legacy usage contains conservative UTF-8 byte estimates with
`provider_reported = false`; it is not a tokenizer measurement or an invoice.
Chat requests without returned usage are likewise marked unreported. Both
modes have deterministic CI fixtures; live provider quality remains **not run**.

## Gemini native history

The GenerateContent adapter sends JSON-schema function declarations and parses
all native function calls in response order. Tool results are paired by call ID
and returned as functionResponse parts in original call order in one user turn
for parallel calls, even when results arrive in reverse order.
Upstream IDs are retained when present; missing IDs receive a durable unique
synthetic ID. Synthetic IDs are never inserted into signed native response parts.
System instructions use the separate systemInstruction field.

Bounded provider/model-specific assistant metadata preserves native parts and
thought signatures exactly through saved conversations, checkpoints and cloning.
Thought-marked text is excluded from visible answer content. Native text is
returned as text even when a code example resembles the plaintext tool shim. Malformed parts,
non-object arguments, duplicate IDs, changed signed content, orphan results and
incompatible provider/model history fail closed. Native history cannot fail over
to a provider or model that cannot replay it. Signed history and its following
messages stay pinned under context pressure; insufficient context rejects the
request before provider I/O. Usage includes thought tokens in output accounting.

Responses are limited to 1 MiB, native messages to 64 parts, and opaque replay
payloads to 256 KiB. Replay state is not a tool permission. Tool calls still pass
through the declaration, namespace, capability, MAC, approval and cgroup gate.
The wiremock and kernel restart tests are fixtures; live Gemini evidence remains
**not run**. Schema 11 prevents an older reader from discarding replay state.
Custom Rust adapters constructing StandardMessage or LlmResponse literals must
initialize the new optional provider_metadata field, normally to None.

The contracts follow Google's [GenerateContent API reference](https://ai.google.dev/api/generate-content)
and [thinking state documentation](https://ai.google.dev/gemini-api/docs/thinking).

### Local-provider streaming

Ollama requests native NDJSON and emits each content fragment as its record
arrives. UTF-8 survives HTTP chunk boundaries; terminal `done` supplies prompt,
output and cached usage. The complete wire is capped at 8 MiB and each record at
1 MiB. Native function calls are bounded, ordered by their indexes, validated as
JSON objects and returned only with a terminal record. Unknown or truncated
records fail; visible failures cannot restart or fail over. Thinking fields are
not displayed; this change preserves the existing text/tool history contract.

A model without a tool template retains its one retry without tool definitions
and the existing governed plaintext recovery. Both sends are admitted through
the current durable request/token budget, and actual attempts are reconciled on
success, failure or cancellation. No extra tool execution path is introduced.

Candle publishes stateful tokenizer suffixes during actual sampled-token
decode, through a bounded four-item worker bridge. It buffers incomplete UTF-8,
flushes only the pending tokenizer tail, and refuses a terminal response if its
published prefix differs from the original batch decode. Output is capped at
64 KiB; a tokenizer that revises its published prefix fails closed. Cancellation,
deadlines and dropped futures signal the worker; cancellation/deadline close
the bridge before awaiting the existing five-second cleanup bound. Model cache
state resets between independent turns, and lock acquisition is cancellable.

CI uses a controlled token source with the same detokenizer/worker bridge and
shared capability conformance. This proves incremental transport and cleanup;
it is not real GGUF inference or model-quality evidence. The protected
on-device report is now schema 2 and must prove actual multi-delta decode,
byte-identical stream/batch output for the same prompt/seed, and cancellation
after a decoded delta. Older reports cannot authorize promotion. The gated
real-model test and protected artifact remain **Not run** on this source.

## On-device boundary

The feature-gated Candle adapter is a CPU-only, in-process GGUF path. It:

- validates file metadata against a configurable 16 GiB default before parsing;
- supports a configurable 4,096-token default context ceiling and output clamp;
- requires a matching tokenizer and explicit Simple, ChatML, or Llama 3
  template;
- checks cancellation before tokenization, between 64-token prefill chunks, and
  on every decode token;
- serializes inference per loaded model and reports the configured stable model
  identifier;
- cleanly rejects missing, corrupt, and oversized models.

It does not support GPU execution, arbitrary GGUF architectures, native tools,
multimodal input, batching, or provider-style input-token usage. A real model is
therefore qualified only by the protected
`on-device-qualification.yml` workflow on a repository-owned runner. Model
weights are never fetched by pull-request CI.

The workflow accepts only an existing `vX.Y.Z` or `vX.Y.Z-rc.N` tag that points
to its exact clean checkout. Protected environment variables supply absolute,
non-symlink model and tokenizer paths plus a stable hardware ID; paths, prompts,
generated text, and weights never enter dispatch history or the artifact. The
bounded report binds the source commit and release candidate to SHA-256 model,
tokenizer, and configuration identities. It records load, bounded generation,
peak RSS, and cancellation latency against explicit targets.

Cancellation qualification is stronger than observing an API error: the
adapter signals its blocking inference worker and waits for that worker to
finish before returning cancellation or timeout. Failure to drain within the
bounded cleanup interval fails closed. The retained report still sets
`production_claim_allowed` to false. It becomes usable on-device proof only
after the exact artifact and runner provenance are independently reviewed, and
whole-product promotion still requires every other release gate. This
repository has implemented and regression-tested the gate, but has not yet
published an independently approved real-model artifact.

## Durable retrieval memory

Facts persist the embedding model ID, version, dimension, content hash, and
vector. Query validates all five fields plus finite numeric values. A stale,
legacy, malformed, wrong-dimension, or content-mismatched vector is
deterministically rebuilt and persisted before ranking.

The public wire protocol and Rust SDK support store, semantic query, update,
delete, and full-agent reindex. The context manager retains per-agent fact rows
and search indexes instead of rebuilding them for every query. Deterministic
planes are shared; vectors and buckets remain private. Mutations are agent-owned;
tests cover
cross-agent denial, 160 concurrent writes without loss, large top-k queries,
corrupt/stale rebuilds, and tenant purge that removes runtime/memory artifacts
without damaging another tenant or deleting durable agent identity history.

The default offline embedding is `blended-feature-hash` version 2 at 256
dimensions. It is deterministic and dependency-free; it is not a neural
embedding model and should not be described as equivalent to one. An
[opt-in HTTP embedding backend](HTTP_EMBEDDINGS.md) supports configured
OpenAI-compatible/Ollama services with typed failures, model/dimension repair and
same-corpus comparison. Actual neural-model quality remains not run.

### Exact-vs-ANN gate

`memory-qualification` builds the same corpus into exact cosine and deterministic
LSH indexes, runs planted queries, emits JSON evidence, and fails when:

- mean recall@10 is below `0.80`; or
- exact/ANN top-1 agreement is below `0.99`; or
- ANN query p95 is not below exact p95 at 10,000 or more items.

Run it with:

```bash
cargo run -p os-benchmark --bin memory-qualification --locked
```

The default corpus is 10,000 items and 100 queries. A local development-profile
run on 2026-07-25 produced recall@10 `1.0` and top-1 agreement `1.0`. Its ANN
p95 (`44.260 ms`) was slower than exact search (`25.052 ms`) on that host, so
this is quality evidence—not a performance SLO. The CI artifact records each
runner's build/query timing and Linux resident memory. The retained cache,
binary-embedding migration, deterministic ordering and revised performance gate
are described in [memory retrieval](MEMORY_RETRIEVAL.md). The
[2026-10-08 Linux fixture](../benchmarks/retrieval/2026-10-08-linux-10k/README.md)
passed with recall/top-one agreement 1.0 and ANN p95 15.228 ms versus exact
17.851 ms; it measures index searches and excludes database warming.
The [2026-10-08 100k context fixture](../benchmarks/retrieval/2026-10-08-linux-100k/README.md)
passes the actual API under 60 seconds of concurrent updates and queries: cold
16.035 seconds, warm p95 135.619 ms, concurrent-read p95 839.088 ms and process
peak RSS 398,667,776 bytes. Recall/top-one are 1.0 before and after mutation;
189 reads/189 writes preserve all facts and the foreign sentinel. These are
synthetic runner-specific results. Target deployment and 24-hour soak goals remain
[issue #125](https://github.com/surya-koritala/starlings/issues/125).

## Protected evidence workflows

- `live-provider-qualification.yml` runs fixtures every night and executes
  bounded live contracts only for the comma-separated provider IDs in the
  repository variable `STARLINGS_LIVE_PROVIDER_SET` (or the explicit manual
  dispatch input). Use `all` only when every backend is deliberately
  provisioned. The checked-in planner rejects unknown/duplicate IDs, cancels a
  stale approval-bound run when newer source is scheduled, and retains an
  exact-commit readiness artifact.
- An empty provider set fails with explicit `not_run` evidence before entering
  the protected environment. Once a provider is selected, its job must report
  `passed`; a missing credential, endpoint, deployment, or model is retained as
  `not_run` but fails the workflow. Consequently neither an empty setup nor an
  approved-but-incomplete setup can create a green live-evidence claim.
- Keep credentials/endpoints in the `provider-qualification` environment and
  model/API selections in that environment's variables. The dynamic matrix
  contains only selected providers, so unselected jobs never request
  environment approval and never receive a credential expression.
- `on-device-qualification.yml` binds a provisioned real GGUF model and
  tokenizer to one exact tagged release candidate, verifies bounded load,
  generation, cancellation drain, and peak RSS on a repository-owned CPU
  runner, and retains only non-sensitive digest-bound evidence for 90 days.
- Pull-request CI runs adapter fixtures, memory correctness/concurrency tests,
  the exact-vs-ANN quality gate, Clippy, and the full workspace regressions.

Production promotion requires reviewed `passed` artifacts for every provider
and on-device configuration the release claims to support. Providers without
such evidence remain experimental even when their fixtures pass.
