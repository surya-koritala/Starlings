# Configuration reference

<!-- Generated from the configuration structs by `cargo test -p starlings-cli --test config_reference`; regenerate with STARLINGS_UPDATE_CONFIG_REFERENCE=1. Do not edit by hand. -->

Every key of the configuration file (`starlings config path` prints where it is) with its
type and default. Read one with `starlings config get KEY`, change one with
`starlings config set KEY VALUE`, or open the file with `starlings config edit`.
`starlings config list` shows the values in effect. In a key, `<name>` is a name you
choose and `[]` marks the entries of a list of tables (`[[table]]` in the file).

## `[acp]`

| Key | Type | Default |
|---|---|---|
| `acp.chat_commands` | boolean | unset |
| `acp.default_mode` | string, optional | unset |
| `acp.images` | boolean | unset |
| `acp.list_models` | boolean | unset |
| `acp.questions` | boolean | unset |

## `[agent]`

| Key | Type | Default |
|---|---|---|
| `agent.messaging_tools` | boolean | unset |
| `agent.system_prompt` | string, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `allow_workspace_hooks` | boolean | `false` |
| `api_keys` | table of string | `{}` |

## `[approvals]`

| Key | Type | Default |
|---|---|---|
| `approvals.always_allow` | list of tables | unset |

## `[approvals.always_allow[]]`

| Key | Type | Default |
|---|---|---|
| `approvals.always_allow[].argv` | list of string | unset |
| `approvals.always_allow[].digest` | string, optional | unset |
| `approvals.always_allow[].options` | list of string | unset |
| `approvals.always_allow[].path` | string, optional | unset |
| `approvals.always_allow[].tool` | string | unset |
| `approvals.always_allow[].workspace` | string, optional | unset |

## `[approvals]`

| Key | Type | Default |
|---|---|---|
| `approvals.mode` | one of manual, smart, off, optional | unset |
| `approvals.screen_timeout_secs` | integer | unset |
| `approvals.smart_deny` | one of deny, ask | unset |

## `[auth]`

| Key | Type | Default |
|---|---|---|
| `auth.adopt_external_logins` | boolean | `false` |
| `auth.open_browser` | boolean | `true` |
| `auth.providers` | table of tables | unset |

## `[auth.providers.<name>]`

| Key | Type | Default |
|---|---|---|
| `auth.providers.<name>.authorize_url` | string, optional | unset |
| `auth.providers.<name>.client_id` | string, optional | unset |
| `auth.providers.<name>.client_secret_env` | string, optional | unset |
| `auth.providers.<name>.device_pkce` | boolean, optional | unset |
| `auth.providers.<name>.device_url` | string, optional | unset |
| `auth.providers.<name>.flow` | string, optional | unset |
| `auth.providers.<name>.provider` | string, optional | unset |
| `auth.providers.<name>.redirect_path` | string, optional | unset |
| `auth.providers.<name>.redirect_port` | integer, optional | unset |
| `auth.providers.<name>.scopes` | list of string | unset |
| `auth.providers.<name>.subscription` | boolean, optional | unset |
| `auth.providers.<name>.token_url` | string, optional | unset |

## `[auth]`

| Key | Type | Default |
|---|---|---|
| `auth.refresh_margin_secs` | integer | `300` |
| `auth.subscription_sign_in` | boolean | `false` |
| `auth.timeout_secs` | integer | `0` |

## Top level

| Key | Type | Default |
|---|---|---|
| `azure_api_version` | string, optional | unset |
| `azure_deployment` | string, optional | unset |
| `azure_endpoint` | string, optional | unset |

## `[backup]`

| Key | Type | Default |
|---|---|---|
| `backup.enabled` | boolean | `false` |
| `backup.interval_seconds` | integer | `3600` |
| `backup.keep_latest` | integer | `24` |
| `backup.max_age_seconds` | integer | `604800` |
| `backup.root` | string, optional | unset |
| `backup.run_on_start` | boolean | `true` |
| `backup.signing_key_id` | string, optional | unset |
| `backup.signing_key_path` | string, optional | unset |

## `[browser]`

| Key | Type | Default |
|---|---|---|
| `browser.allowed_hosts` | list of string | `[]` |
| `browser.allowed_ports` | list of integer | `[]` |
| `browser.api_key_env` | string, optional | unset |
| `browser.api_url` | string, optional | unset |
| `browser.attach_launch` | boolean | `false` |
| `browser.attach_port` | integer | `9222` |
| `browser.backend` | one of local, attach, browserbase, browser_use, firecrawl, lightpanda, camofox | `"local"` |
| `browser.cdp_url` | string, optional | unset |
| `browser.denied_hosts` | list of string | `[]` |
| `browser.enabled` | boolean | `false` |
| `browser.endpoint` | string, optional | unset |
| `browser.endpoint_key_env` | string, optional | unset |
| `browser.engine_args` | list of string | `[]` |
| `browser.engine_proxy` | boolean | `true` |
| `browser.executable` | string, optional | unset |
| `browser.idle_timeout_secs` | integer | `300` |
| `browser.no_sandbox` | boolean | `false` |
| `browser.profile_dir` | string, optional | unset |
| `browser.project_id` | string, optional | unset |
| `browser.project_id_env` | string, optional | unset |
| `browser.script_approval` | one of none, user | `"none"` |
| `browser.script_max_result_bytes` | integer | `65536` |
| `browser.script_timeout_secs` | integer | `20` |
| `browser.session_options` | value | unset |
| `browser.session_timeout_secs` | integer | `0` |
| `browser.vault_approval` | one of none, user | `"none"` |

## `[budgets]`

| Key | Type | Default |
|---|---|---|
| `budgets.agent_tokens_per_min` | integer | `0` |
| `budgets.compaction_summary_max_tokens` | integer | `2048` |
| `budgets.context_spill_retention_seconds` | integer | `2592000` |

## `[budgets.default_token_pricing]`

| Key | Type | Default |
|---|---|---|
| `budgets.default_token_pricing.cached_input_usd_per_1k_tokens` | number | unset |
| `budgets.default_token_pricing.input_usd_per_1k_tokens` | number | unset |
| `budgets.default_token_pricing.output_usd_per_1k_tokens` | number | unset |

## `[budgets]`

| Key | Type | Default |
|---|---|---|
| `budgets.global_max_context_storage_bytes` | integer | `0` |
| `budgets.global_max_context_tokens` | integer | `0` |
| `budgets.max_concurrent` | integer | `0` |
| `budgets.max_concurrent_tool_calls` | integer | `0` |
| `budgets.max_context_storage_bytes` | integer | `0` |
| `budgets.max_context_tokens` | integer | `0` |
| `budgets.max_malformed_tool_calls` | integer | `25` |
| `budgets.max_output_tokens_per_request` | integer | `0` |
| `budgets.max_provider_wait_seconds` | integer | `0` |
| `budgets.max_request_seconds` | integer | `0` |
| `budgets.max_steps` | integer | `0` |
| `budgets.max_tool_calls` | integer | `0` |
| `budgets.max_turn_seconds` | integer | `0` |
| `budgets.max_usd` | number | `0.0` |
| `budgets.max_waiting_turns` | integer | `0` |
| `budgets.per_agent_max_usd` | number | `0.0` |
| `budgets.per_tenant_max_usd` | number | `0.0` |
| `budgets.provider_model_token_pricing` | table of table of tables | `{}` |

## `[budgets.provider_model_token_pricing.<name>.<name>]`

| Key | Type | Default |
|---|---|---|
| `budgets.provider_model_token_pricing.<name>.<name>.cached_input_usd_per_1k_tokens` | number | unset |
| `budgets.provider_model_token_pricing.<name>.<name>.input_usd_per_1k_tokens` | number | unset |
| `budgets.provider_model_token_pricing.<name>.<name>.output_usd_per_1k_tokens` | number | unset |

## `[budgets]`

| Key | Type | Default |
|---|---|---|
| `budgets.provider_pricing` | table of number | `{}` |
| `budgets.provider_token_pricing` | table of tables | `{}` |

## `[budgets.provider_token_pricing.<name>]`

| Key | Type | Default |
|---|---|---|
| `budgets.provider_token_pricing.<name>.cached_input_usd_per_1k_tokens` | number | unset |
| `budgets.provider_token_pricing.<name>.input_usd_per_1k_tokens` | number | unset |
| `budgets.provider_token_pricing.<name>.output_usd_per_1k_tokens` | number | unset |

## `[budgets]`

| Key | Type | Default |
|---|---|---|
| `budgets.rpm` | integer | `0` |
| `budgets.summarize_on_budget_stop` | boolean | `true` |
| `budgets.tenant_max_context_storage_bytes` | integer | `0` |
| `budgets.tenant_max_context_tokens` | integer | `0` |
| `budgets.tenant_tokens_per_min` | integer | `0` |
| `budgets.tpm` | integer | `0` |
| `budgets.usd_per_1k_tokens` | number | `0.0` |

## Top level

| Key | Type | Default |
|---|---|---|
| `chat` | table of value | unset |

## `[cluster_raft]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.authority_cluster_id` | string | `""` |
| `cluster_raft.authority_genesis_members` | list of tables | `[]` |

## `[cluster_raft.authority_genesis_members[]]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.authority_genesis_members[].application_endpoint` | string | unset |
| `cluster_raft.authority_genesis_members[].application_node_id` | string | unset |
| `cluster_raft.authority_genesis_members[].application_tls_server_certificate_sha256` | string, optional | unset |
| `cluster_raft.authority_genesis_members[].identity_public_key` | string | unset |

## `[cluster_raft]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.authority_genesis_principals` | list of tables | `[]` |

## `[cluster_raft.authority_genesis_principals[]]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.authority_genesis_principals[].allowed_command_classes` | list of one of membership, ownership, principal_admin, transport_admin | unset |
| `cluster_raft.authority_genesis_principals[].expires_at` | string, optional | unset |
| `cluster_raft.authority_genesis_principals[].generation` | integer | unset |
| `cluster_raft.authority_genesis_principals[].kind` | one of operator, tenant | unset |
| `cluster_raft.authority_genesis_principals[].principal_id` | string | unset |
| `cluster_raft.authority_genesis_principals[].public_key` | string | unset |
| `cluster_raft.authority_genesis_principals[].revoked` | boolean | unset |
| `cluster_raft.authority_genesis_principals[].tenant_id` | string, optional | unset |

## `[cluster_raft]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.authority_members` | list of tables | `[]` |

## `[cluster_raft.authority_members[]]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.authority_members[].application_endpoint` | string | unset |
| `cluster_raft.authority_members[].application_node_id` | string | unset |
| `cluster_raft.authority_members[].application_tls_server_certificate_sha256` | string, optional | unset |
| `cluster_raft.authority_members[].identity_public_key` | string | unset |

## `[cluster_raft]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.bind_outbound_to_listen_ip` | boolean | `false` |
| `cluster_raft.bootstrap` | boolean | `false` |
| `cluster_raft.client_certificate_path` | string, optional | unset |
| `cluster_raft.client_private_key_path` | string, optional | unset |
| `cluster_raft.cluster_name` | string | `"starlings"` |
| `cluster_raft.destination_authority` | one of online_quorum, optional | unset |
| `cluster_raft.election_timeout_max_ms` | integer | `1000` |
| `cluster_raft.election_timeout_min_ms` | integer | `500` |
| `cluster_raft.enabled` | boolean | `false` |
| `cluster_raft.handshake_timeout_ms` | integer | `5000` |
| `cluster_raft.heartbeat_interval_ms` | integer | `100` |
| `cluster_raft.inbound_request_timeout_ms` | integer | `15000` |
| `cluster_raft.install_snapshot_timeout_ms` | integer | `10000` |
| `cluster_raft.listen_addr` | string | `"127.0.0.1:8788"` |
| `cluster_raft.max_frame_bytes` | integer | `8388608` |
| `cluster_raft.max_in_flight_connections` | integer | `128` |
| `cluster_raft.max_payload_entries` | integer | `300` |
| `cluster_raft.members` | list of tables | `[]` |

## `[cluster_raft.members[]]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.members[].application_endpoint` | string | unset |
| `cluster_raft.members[].application_node_id` | string | unset |
| `cluster_raft.members[].application_tls_server_certificate_sha256` | string, optional | unset |
| `cluster_raft.members[].endpoint` | string | unset |
| `cluster_raft.members[].identity_public_key` | string | unset |
| `cluster_raft.members[].node_id` | integer | unset |
| `cluster_raft.members[].server_name` | string | unset |
| `cluster_raft.members[].tls_certificate_sha256` | string | unset |
| `cluster_raft.members[].tls_certificate_sha256_overlap` | list of string | unset |
| `cluster_raft.members[].tls_client_certificate_sha256` | string | unset |
| `cluster_raft.members[].tls_client_certificate_sha256_overlap` | list of string | unset |

## `[cluster_raft]`

| Key | Type | Default |
|---|---|---|
| `cluster_raft.node_id` | integer | `0` |
| `cluster_raft.peer_ca_path` | string, optional | unset |
| `cluster_raft.server_certificate_path` | string, optional | unset |
| `cluster_raft.server_private_key_path` | string, optional | unset |
| `cluster_raft.transport_trust_generation` | integer | `0` |
| `cluster_raft.transport_trust_overlap_not_after` | string, optional | unset |
| `cluster_raft.voter_ids` | list of integer | `[]` |
| `cluster_raft.voter_set_generation` | integer | `0` |

## `[code_execution]`

| Key | Type | Default |
|---|---|---|
| `code_execution.allowed_tools` | list of string | unset |
| `code_execution.enabled` | boolean | unset |
| `code_execution.interpreter` | string | unset |
| `code_execution.max_output_bytes` | integer | unset |
| `code_execution.max_tool_calls` | integer | unset |
| `code_execution.timeout_secs` | integer | unset |

## `[compaction]`

| Key | Type | Default |
|---|---|---|
| `compaction.micro_compact` | boolean | unset |
| `compaction.protect_last_n` | integer | unset |
| `compaction.target_ratio` | number | unset |
| `compaction.threshold` | number | unset |

## `[computer_use]`

| Key | Type | Default |
|---|---|---|
| `computer_use.allow_profiles` | list of string | `[]` |
| `computer_use.enabled` | boolean | `false` |

## Top level

| Key | Type | Default |
|---|---|---|
| `data_dir` | string | the platform's data directory |

## `[debug]`

| Key | Type | Default |
|---|---|---|
| `debug.share_url` | string, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `default_model` | string | `""` |

## `[desktop]`

| Key | Type | Default |
|---|---|---|
| `desktop.allow_unresolved_in` | list of string | `[]` |
| `desktop.allowed_apps` | list of string | `[]` |
| `desktop.denied_apps` | list of string | `[]` |
| `desktop.enabled` | boolean | `false` |

## `[desktop.grounding]`

| Key | Type | Default |
|---|---|---|
| `desktop.grounding.base_url` | string, optional | unset |
| `desktop.grounding.coordinate_format` | one of auto, normalized_1000, normalized_1, pixels | `"auto"` |
| `desktop.grounding.coordinate_hints` | list of tables | `[]` |

## `[desktop.grounding.coordinate_hints[]]`

| Key | Type | Default |
|---|---|---|
| `desktop.grounding.coordinate_hints[].coordinate_format` | one of auto, normalized_1000, normalized_1, pixels | unset |
| `desktop.grounding.coordinate_hints[].model` | string | unset |
| `desktop.grounding.coordinate_hints[].note` | string | unset |

## `[desktop.grounding]`

| Key | Type | Default |
|---|---|---|
| `desktop.grounding.max_calls_per_minute` | integer | `10` |
| `desktop.grounding.model` | string, optional | unset |
| `desktop.grounding.provider` | string, optional | unset |

## `[desktop]`

| Key | Type | Default |
|---|---|---|
| `desktop.helper` | string, optional | unset |
| `desktop.max_actions_per_minute` | integer | `30` |
| `desktop.max_run_secs` | integer | `900` |
| `desktop.raw_input` | boolean | `false` |
| `desktop.session` | one of current, isolated | `"current"` |

## `[desktop_ui]`

| Key | Type | Default |
|---|---|---|
| `desktop_ui.enabled` | boolean | unset |

## `[display]`

| Key | Type | Default |
|---|---|---|
| `display.interface` | string | `"auto"` |
| `display.resume_history` | integer | `12` |
| `display.show_cost` | boolean | `false` |
| `display.show_usage` | boolean | `true` |
| `display.suggest_commands` | boolean | `true` |

## `[embeddings]`

| Key | Type | Default |
|---|---|---|
| `embeddings.api_key_env` | string, optional | unset |
| `embeddings.batch_size` | integer | unset |
| `embeddings.dimensions` | integer | unset |
| `embeddings.endpoint` | string | unset |
| `embeddings.expected_response_model` | string, optional | unset |
| `embeddings.model` | string | unset |
| `embeddings.protocol` | one of openai-compatible, ollama | unset |
| `embeddings.request_dimensions` | boolean | unset |
| `embeddings.timeout_seconds` | integer | unset |
| `embeddings.version` | integer | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `fallback` | list of tables | unset |

## `[fallback[]]`

| Key | Type | Default |
|---|---|---|
| `fallback[].base_url` | string, optional | unset |
| `fallback[].model` | string, optional | unset |
| `fallback[].provider` | string | unset |

## `[files]`

| Key | Type | Default |
|---|---|---|
| `files.protected` | list of string, optional | unset |
| `files.write_approval` | one of off, protected, all, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `hooks` | list of tables | unset |

## `[hooks[]]`

| Key | Type | Default |
|---|---|---|
| `hooks[].blocking` | boolean, optional | unset |
| `hooks[].command` | list of string | unset |
| `hooks[].event` | one of pre_tool_use, tool_start, post_tool_use, tool_error, pre_llm_call, post_llm_call, llm_error, pre_provider_request, post_provider_request, provider_request_error, pre_auxiliary_call, post_auxiliary_call, rate_limited, stream_start, stream_delta, stream_end, user_prompt_submit, turn_start, turn_end, turn_paused, turn_resumed, turn_interrupted, steering_applied, session_start, session_open, session_end, session_reset, session_fork, session_delete, pre_compact, post_compact, approval_requested, approval_resolved, question_asked, question_answered, subagent_start, subagent_stop, skill_loaded, memory_write, gateway_startup, pre_gateway_dispatch, post_gateway_admission, gateway_message_sent, job_run, task_claimed, task_completed, task_blocked, pre_transcription | unset |
| `hooks[].fail_closed` | boolean | unset |
| `hooks[].headers` | table of string | unset |
| `hooks[].name` | string, optional | unset |
| `hooks[].read_only_paths` | list of string | unset |
| `hooks[].rewrite` | boolean | unset |
| `hooks[].timeout_ms` | integer | unset |
| `hooks[].tool` | string, optional | unset |
| `hooks[].url` | string, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `hooks_auto_reload` | boolean | `true` |
| `huggingface_api_mode` | one of text-generation, chat-completions | `"text-generation"` |
| `huggingface_base_url` | string, optional | unset |

## `[integrations]`

| Key | Type | Default |
|---|---|---|
| `integrations.discord_actions` | list of string | unset |
| `integrations.discord_api_url` | string, optional | unset |
| `integrations.discord_timeout_secs` | integer | unset |
| `integrations.discord_token_env` | string, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `llm_provider` | string | `""` |

## `[local_models]`

| Key | Type | Default |
|---|---|---|
| `local_models.context_size` | integer | `0` |
| `local_models.dir` | string, optional | unset |
| `local_models.hub_url` | string | `"https://huggingface.co"` |
| `local_models.port` | integer | `8080` |
| `local_models.server_command` | list of string | `["llama-server"]` |

## `[logging]`

| Key | Type | Default |
|---|---|---|
| `logging.file` | boolean | `true` |
| `logging.level` | string | `"info"` |
| `logging.max_bytes` | integer | `10485760` |
| `logging.max_files` | integer | `5` |

## `[lsp]`

| Key | Type | Default |
|---|---|---|
| `lsp.enabled` | boolean | `true` |
| `lsp.servers` | table of tables | `{}` |

## `[lsp.servers.<name>]`

| Key | Type | Default |
|---|---|---|
| `lsp.servers.<name>.args` | list of string | unset |
| `lsp.servers.<name>.command` | string | unset |
| `lsp.servers.<name>.extensions` | list of string | unset |
| `lsp.servers.<name>.language_id` | string, optional | unset |

## `[lsp]`

| Key | Type | Default |
|---|---|---|
| `lsp.timeout_secs` | integer | `20` |

## Top level

| Key | Type | Default |
|---|---|---|
| `mac_enforcing` | boolean | `true` |
| `mac_rules` | list of tables | `[{"action":"computer_use","decision":"deny","object":"*","subject":"*"},{"action":"read","decision":"allow","object":...` |

## `[mac_rules[]]`

| Key | Type | Default |
|---|---|---|
| `mac_rules[].action` | string | unset |
| `mac_rules[].decision` | string | unset |
| `mac_rules[].object` | string | unset |
| `mac_rules[].subject` | string | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `max_browse_chars` | integer | `16000` |

## `[mcp]`

| Key | Type | Default |
|---|---|---|
| `mcp.auto_reload` | boolean | `true` |
| `mcp.call_timeout_secs` | integer | `600` |

## `[mcp.events]`

| Key | Type | Default |
|---|---|---|
| `mcp.events.events` | list of string | unset |
| `mcp.events.secret_env` | string, optional | unset |
| `mcp.events.webhook_url` | string, optional | unset |

## `[mcp]`

| Key | Type | Default |
|---|---|---|
| `mcp.lazy` | boolean | `true` |
| `mcp.legacy_sse_fallback` | boolean | `true` |
| `mcp.max_restarts` | integer | `3` |
| `mcp.sampling_provider` | string, optional | unset |
| `mcp.servers` | list of tables | `[]` |

## `[mcp.servers[]]`

| Key | Type | Default |
|---|---|---|
| `mcp.servers[].allowed_hosts` | list of string | unset |
| `mcp.servers[].allowed_ports` | list of integer | unset |
| `mcp.servers[].approval` | one of none, user, administrator | unset |
| `mcp.servers[].args` | list of string | unset |
| `mcp.servers[].bearer_token_env` | string, optional | unset |
| `mcp.servers[].command` | string, optional | unset |
| `mcp.servers[].connector` | string, optional | unset |
| `mcp.servers[].elicitation` | boolean | unset |
| `mcp.servers[].enabled` | boolean | unset |
| `mcp.servers[].env` | list of string | unset |
| `mcp.servers[].event_stream` | boolean | unset |
| `mcp.servers[].exclude_tools` | list of string | unset |
| `mcp.servers[].group` | string, optional | unset |
| `mcp.servers[].memory_mb` | integer, optional | unset |
| `mcp.servers[].name` | string | unset |

## `[mcp.servers[].oauth]`

| Key | Type | Default |
|---|---|---|
| `mcp.servers[].oauth.callback_port` | integer, optional | unset |
| `mcp.servers[].oauth.client_id` | string, optional | unset |
| `mcp.servers[].oauth.client_secret_env` | string, optional | unset |
| `mcp.servers[].oauth.scopes` | list of string | unset |

## `[mcp.servers[]]`

| Key | Type | Default |
|---|---|---|
| `mcp.servers[].readonly_paths` | list of string | unset |
| `mcp.servers[].sampling` | boolean | unset |
| `mcp.servers[].sampling_max_tokens` | integer, optional | unset |
| `mcp.servers[].sampling_provider` | string, optional | unset |
| `mcp.servers[].subscribe` | list of string | unset |
| `mcp.servers[].tools` | list of string | unset |
| `mcp.servers[].transport` | one of stdio, http, sse | unset |
| `mcp.servers[].trust_read_only_hints` | boolean | unset |
| `mcp.servers[].url` | string, optional | unset |

## `[media.image]`

| Key | Type | Default |
|---|---|---|
| `media.image.aspect_ratio` | string, optional | unset |
| `media.image.download` | boolean, optional | unset |
| `media.image.max_download_bytes` | integer, optional | unset |
| `media.image.model` | string, optional | unset |
| `media.image.n` | integer, optional | unset |
| `media.image.output_dir` | string, optional | unset |
| `media.image.poll_interval_ms` | integer, optional | unset |
| `media.image.provider` | string, optional | unset |
| `media.image.providers` | table of tables | unset |

## `[media.image.providers.<name>]`

| Key | Type | Default |
|---|---|---|
| `media.image.providers.<name>.api_key_env` | string, optional | unset |
| `media.image.providers.<name>.endpoint` | string, optional | unset |
| `media.image.providers.<name>.image_model` | string, optional | unset |
| `media.image.providers.<name>.model` | string, optional | unset |
| `media.image.providers.<name>.options` | table of value | unset |
| `media.image.providers.<name>.token_file` | string, optional | unset |

## `[media.image]`

| Key | Type | Default |
|---|---|---|
| `media.image.quality` | string, optional | unset |
| `media.image.size` | string, optional | unset |
| `media.image.timeout_secs` | integer, optional | unset |

## `[media.video]`

| Key | Type | Default |
|---|---|---|
| `media.video.aspect_ratio` | string, optional | unset |
| `media.video.download` | boolean, optional | unset |
| `media.video.duration_secs` | integer, optional | unset |
| `media.video.max_download_bytes` | integer, optional | unset |
| `media.video.model` | string, optional | unset |
| `media.video.output_dir` | string, optional | unset |
| `media.video.poll_interval_ms` | integer, optional | unset |
| `media.video.provider` | string, optional | unset |
| `media.video.providers` | table of tables | unset |

## `[media.video.providers.<name>]`

| Key | Type | Default |
|---|---|---|
| `media.video.providers.<name>.api_key_env` | string, optional | unset |
| `media.video.providers.<name>.endpoint` | string, optional | unset |
| `media.video.providers.<name>.image_model` | string, optional | unset |
| `media.video.providers.<name>.model` | string, optional | unset |
| `media.video.providers.<name>.options` | table of value | unset |
| `media.video.providers.<name>.token_file` | string, optional | unset |

## `[media.video]`

| Key | Type | Default |
|---|---|---|
| `media.video.resolution` | string, optional | unset |
| `media.video.timeout_secs` | integer, optional | unset |

## `[media.vision]`

| Key | Type | Default |
|---|---|---|
| `media.vision.auto_shrink` | boolean, optional | unset |
| `media.vision.download_timeout_secs` | integer, optional | unset |
| `media.vision.ffmpeg_command` | list of string | unset |
| `media.vision.frame_interval_secs` | integer, optional | unset |
| `media.vision.frames` | integer, optional | unset |
| `media.vision.max_calls_per_image` | integer, optional | unset |
| `media.vision.max_download_bytes` | integer, optional | unset |
| `media.vision.max_image_bytes` | integer, optional | unset |
| `media.vision.max_images_per_turn` | integer, optional | unset |
| `media.vision.max_output_tokens` | integer, optional | unset |
| `media.vision.max_source_bytes` | integer, optional | unset |
| `media.vision.prompt` | string, optional | unset |
| `media.vision.provider` | string, optional | unset |
| `media.vision.replay_images` | integer, optional | unset |
| `media.vision.resize_command` | list of string | unset |
| `media.vision.resize_timeout_secs` | integer, optional | unset |
| `media.vision.video_api_key_env` | string, optional | unset |
| `media.vision.video_endpoint` | string, optional | unset |
| `media.vision.video_max_bytes` | integer, optional | unset |
| `media.vision.video_model` | string, optional | unset |
| `media.vision.video_native` | boolean, optional | unset |
| `media.vision.video_timeout_secs` | integer, optional | unset |

## `[memory]`

| Key | Type | Default |
|---|---|---|
| `memory.auto_store_responses` | boolean | `false` |
| `memory.consolidation_interval_secs` | integer | `0` |
| `memory.consolidation_max_judge_calls` | integer | `20` |
| `memory.prompt_max_entries` | integer | `8` |
| `memory.prompt_token_budget` | integer | `1024` |
| `memory.query_rewrite` | boolean | `true` |
| `memory.recall_each_turn` | boolean | `false` |
| `memory.review_interval_turns` | integer | `10` |

## `[moa]`

| Key | Type | Default |
|---|---|---|
| `moa.default_preset` | string, optional | unset |
| `moa.enabled` | boolean | `true` |
| `moa.min_references` | integer | `1` |
| `moa.presets` | table of tables | unset |

## `[moa.presets.<name>]`

| Key | Type | Default |
|---|---|---|
| `moa.presets.<name>.aggregator` | string, optional | unset |
| `moa.presets.<name>.aggregator_prompt` | string, optional | unset |
| `moa.presets.<name>.reference_prompt` | string, optional | unset |
| `moa.presets.<name>.references` | list of string | unset |

## `[moa]`

| Key | Type | Default |
|---|---|---|
| `moa.privacy_filter` | string | `"off"` |
| `moa.reference_max_output_tokens` | integer, optional | unset |
| `moa.reference_timeout_secs` | integer | `0` |
| `moa.save_traces` | boolean | `true` |

## `[model_catalog]`

| Key | Type | Default |
|---|---|---|
| `model_catalog.enabled` | boolean | `true` |
| `model_catalog.overrides` | table of tables | unset |

## `[model_catalog.overrides.<name>]`

| Key | Type | Default |
|---|---|---|
| `model_catalog.overrides.<name>.cached_price` | number, optional | unset |
| `model_catalog.overrides.<name>.context_window` | integer, optional | unset |
| `model_catalog.overrides.<name>.input_price` | number, optional | unset |
| `model_catalog.overrides.<name>.max_output_tokens` | integer, optional | unset |
| `model_catalog.overrides.<name>.output_price` | number, optional | unset |
| `model_catalog.overrides.<name>.tool_calls` | boolean, optional | unset |
| `model_catalog.overrides.<name>.vision` | boolean, optional | unset |

## `[model_catalog]`

| Key | Type | Default |
|---|---|---|
| `model_catalog.ttl_hours` | integer | `24` |
| `model_catalog.url` | string | `"https://models.dev/api.json"` |

## `[models]`

| Key | Type | Default |
|---|---|---|
| `models.approval` | string, optional | unset |
| `models.auxiliary` | string, optional | unset |
| `models.compaction` | string, optional | unset |
| `models.flock_follower` | string, optional | unset |
| `models.flock_lead` | string, optional | unset |
| `models.mcp` | string, optional | unset |
| `models.moa_aggregator` | string, optional | unset |
| `models.moa_reference` | string, optional | unset |
| `models.review` | string, optional | unset |
| `models.subagent` | string, optional | unset |
| `models.title` | string, optional | unset |
| `models.triage` | string, optional | unset |
| `models.verifier` | string, optional | unset |
| `models.vision` | string, optional | unset |

## `[network]`

| Key | Type | Default |
|---|---|---|
| `network.force_ipv4` | boolean | `false` |
| `network.no_proxy` | string, optional | unset |
| `network.proxy` | string, optional | unset |

## `[orchestrator]`

| Key | Type | Default |
|---|---|---|
| `orchestrator.auto_approve` | string, optional | unset |

## `[orchestrator.child]`

| Key | Type | Default |
|---|---|---|
| `orchestrator.child.max_steps` | integer, optional | unset |
| `orchestrator.child.max_tokens` | integer, optional | unset |
| `orchestrator.child.max_tool_calls` | integer, optional | unset |
| `orchestrator.child.wall_time_secs` | integer, optional | unset |

## `[orchestrator]`

| Key | Type | Default |
|---|---|---|
| `orchestrator.enabled` | boolean | `false` |
| `orchestrator.max_depth` | integer, optional | unset |
| `orchestrator.max_fan_out` | integer, optional | unset |
| `orchestrator.max_rate_limit_wait_secs` | integer, optional | unset |
| `orchestrator.max_repair_rounds` | integer, optional | unset |
| `orchestrator.mode` | string, optional | unset |

## `[orchestrator.verifier]`

| Key | Type | Default |
|---|---|---|
| `orchestrator.verifier.allow_commands` | boolean | `false` |
| `orchestrator.verifier.max_steps` | integer, optional | unset |
| `orchestrator.verifier.max_tokens` | integer, optional | unset |
| `orchestrator.verifier.max_tool_calls` | integer, optional | unset |
| `orchestrator.verifier.model` | string, optional | unset |
| `orchestrator.verifier.provider` | string, optional | unset |
| `orchestrator.verifier.wall_time_secs` | integer, optional | unset |

## `[otel]`

| Key | Type | Default |
|---|---|---|
| `otel.capture_content` | boolean | `false` |
| `otel.enabled` | boolean | `false` |
| `otel.endpoint` | string, optional | unset |
| `otel.export_timeout_seconds` | integer | `10` |
| `otel.headers` | table of string | `{}` |
| `otel.max_queue_size` | integer | `2048` |
| `otel.service_name` | string, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `permission_profile` | string | `"standard"` |
| `platform_hints` | table of string | unset |
| `policy_file` | string, optional | unset |

## `[privacy]`

| Key | Type | Default |
|---|---|---|
| `privacy.logs` | boolean | unset |
| `privacy.outbound` | boolean | unset |
| `privacy.receipts` | boolean | unset |
| `privacy.redact_emails` | boolean | unset |
| `privacy.redact_phone_numbers` | boolean | unset |

## `[project_instructions]`

| Key | Type | Default |
|---|---|---|
| `project_instructions.enabled` | boolean | `true` |
| `project_instructions.injection_scan` | one of off, warn, block | `"warn"` |
| `project_instructions.max_bytes` | integer | `32768` |
| `project_instructions.subdirectory_hints` | boolean | `true` |

## `[provider]`

| Key | Type | Default |
|---|---|---|
| `provider.acp_command` | list of string | unset |
| `provider.acp_permission` | string, optional | unset |
| `provider.api` | string, optional | unset |
| `provider.api_key_env` | string, optional | unset |
| `provider.api_key_envs` | list of string | unset |
| `provider.base_url` | string, optional | unset |

## `[provider.capabilities]`

| Key | Type | Default |
|---|---|---|
| `provider.capabilities.context_window` | integer, optional | unset |
| `provider.capabilities.forced_tool_choice` | boolean, optional | unset |
| `provider.capabilities.json_schema_output` | boolean, optional | unset |
| `provider.capabilities.max_output_tokens` | integer, optional | unset |
| `provider.capabilities.prompt_caching` | boolean, optional | unset |
| `provider.capabilities.reasoning_content` | boolean, optional | unset |
| `provider.capabilities.reasoning_effort` | one of none, reasoning_effort, reasoning, native, optional | unset |
| `provider.capabilities.tool_calls` | boolean, optional | unset |
| `provider.capabilities.vision` | boolean, optional | unset |

## `[provider]`

| Key | Type | Default |
|---|---|---|
| `provider.context_bytes_per_token` | integer | `3` |
| `provider.core_tools` | list of string | `["read_file","write_file","edit_file","list_directory","search_files","create_directory","run_command","git_status","...` |
| `provider.extra_body` | table of value | unset |
| `provider.guardrail_id` | string, optional | unset |
| `provider.guardrail_version` | string, optional | unset |
| `provider.headers` | table of string | unset |
| `provider.max_offered_tools` | integer | `25` |
| `provider.max_output_tokens` | integer, optional | unset |

## `[provider.openrouter]`

| Key | Type | Default |
|---|---|---|
| `provider.openrouter.allow_fallbacks` | boolean, optional | unset |
| `provider.openrouter.data_collection` | string, optional | unset |
| `provider.openrouter.ignore` | list of string | unset |
| `provider.openrouter.min_coding_score` | value, optional | unset |
| `provider.openrouter.models` | list of string | unset |
| `provider.openrouter.only` | list of string | unset |
| `provider.openrouter.order` | list of string | unset |
| `provider.openrouter.require_parameters` | boolean, optional | unset |
| `provider.openrouter.response_cache` | boolean, optional | unset |
| `provider.openrouter.response_cache_ttl` | integer, optional | unset |
| `provider.openrouter.sort` | string, optional | unset |

## `[provider]`

| Key | Type | Default |
|---|---|---|
| `provider.pool_strategy` | string, optional | unset |
| `provider.project` | string, optional | unset |
| `provider.prompt_caching` | boolean | `true` |
| `provider.reasoning_effort` | one of minimal, low, medium, high, xhigh, max, optional | unset |
| `provider.region` | string, optional | unset |
| `provider.service_tier` | string, optional | unset |
| `provider.show_thinking` | boolean | `true` |
| `provider.thinking` | one of off, adaptive, optional | unset |
| `provider.tool_mode` | one of auto, native, json-schema, prompt | `"auto"` |

## Top level

| Key | Type | Default |
|---|---|---|
| `provider_routing` | table of tables | `{}` |

## `[provider_routing.<name>]`

| Key | Type | Default |
|---|---|---|
| `provider_routing.<name>.allow_local_to_cloud` | boolean | unset |
| `provider_routing.<name>.required_region` | string, optional | unset |
| `provider_routing.<name>.tool_incompatible_primary` | one of degraded-shim, reject | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `providers` | table of tables | unset |

## `[providers.<name>]`

| Key | Type | Default |
|---|---|---|
| `providers.<name>.api` | string, optional | unset |
| `providers.<name>.api_key_env` | string, optional | unset |
| `providers.<name>.base_url` | string, optional | unset |

## `[providers.<name>.capabilities]`

| Key | Type | Default |
|---|---|---|
| `providers.<name>.capabilities.context_window` | integer, optional | unset |
| `providers.<name>.capabilities.forced_tool_choice` | boolean, optional | unset |
| `providers.<name>.capabilities.json_schema_output` | boolean, optional | unset |
| `providers.<name>.capabilities.max_output_tokens` | integer, optional | unset |
| `providers.<name>.capabilities.prompt_caching` | boolean, optional | unset |
| `providers.<name>.capabilities.reasoning_content` | boolean, optional | unset |
| `providers.<name>.capabilities.reasoning_effort` | one of none, reasoning_effort, reasoning, native, optional | unset |
| `providers.<name>.capabilities.tool_calls` | boolean, optional | unset |
| `providers.<name>.capabilities.vision` | boolean, optional | unset |

## `[providers.<name>]`

| Key | Type | Default |
|---|---|---|
| `providers.<name>.extra_body` | table of value | unset |
| `providers.<name>.headers` | table of string | unset |
| `providers.<name>.kind` | string | unset |
| `providers.<name>.model` | string, optional | unset |

## `[receipts]`

| Key | Type | Default |
|---|---|---|
| `receipts.include_content` | boolean | `false` |
| `receipts.signing_key_path` | string, optional | unset |

## `[run]`

| Key | Type | Default |
|---|---|---|
| `run.budget_notice_percent` | integer | `80` |
| `run.budget_seconds` | integer | `0` |
| `run.desktop_app` | string, optional | unset |
| `run.disabled_tools` | list of string | `[]` |
| `run.pass_session_id` | boolean | `false` |
| `run.prefill_messages_file` | string, optional | unset |
| `run.profile_file` | string, optional | unset |
| `run.safe_mode` | boolean | `false` |
| `run.skills` | list of string | `[]` |
| `run.source` | string | `"cli"` |
| `run.toolsets` | list of string | `[]` |
| `run.usage_file` | string, optional | unset |
| `run.worktree` | boolean | `false` |
| `run.yolo` | boolean | `false` |

## Top level

| Key | Type | Default |
|---|---|---|
| `sandbox` | table of value | unset |

## `[secrets]`

| Key | Type | Default |
|---|---|---|
| `secrets.env` | table of string | unset |
| `secrets.provider_key` | string, optional | unset |

## `[security]`

| Key | Type | Default |
|---|---|---|
| `security.advisories_url` | string, optional | unset |
| `security.injection_scan` | one of off, warn, block | unset |
| `security.mode` | one of open, guarded, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `service_dir` | string, optional | unset |

## `[sessions]`

| Key | Type | Default |
|---|---|---|
| `sessions.auto_archive_days` | integer | `0` |
| `sessions.auto_prune` | boolean | `false` |
| `sessions.auto_title` | boolean | `true` |
| `sessions.restore_cwd` | boolean | `true` |
| `sessions.retention_days` | integer | `90` |
| `sessions.scope` | string | `"workspace"` |

## Top level

| Key | Type | Default |
|---|---|---|
| `setup_complete` | boolean | `false` |

## `[skills]`

| Key | Type | Default |
|---|---|---|
| `skills.archive_after_days` | integer | `30` |
| `skills.curator` | boolean | `true` |
| `skills.enabled` | boolean | `true` |
| `skills.index` | one of compact, full | `"compact"` |
| `skills.inline_shell` | boolean | `true` |
| `skills.offer_manage` | boolean | `true` |
| `skills.offer_propose` | boolean | `false` |
| `skills.prompt_max_skills` | integer | `64` |
| `skills.prompt_token_budget` | integer | `2048` |
| `skills.restrict_to_declared` | boolean, optional | unset |
| `skills.review_tool_calls` | integer | `10` |
| `skills.stale_after_days` | integer | `14` |
| `skills.starter` | boolean | `true` |
| `skills.template_vars` | boolean | `true` |

## `[storage_encryption]`

| Key | Type | Default |
|---|---|---|
| `storage_encryption.key_path` | string, optional | unset |
| `storage_encryption.required` | boolean | `false` |
| `storage_encryption.retired_key_paths` | list of string | `[]` |

## `[task_board]`

| Key | Type | Default |
|---|---|---|
| `task_board.enabled` | boolean | unset |
| `task_board.list_limit` | integer | unset |
| `task_board.max_attachment_bytes` | integer | unset |
| `task_board.stale_action` | one of flag, requeue | unset |
| `task_board.stale_after_seconds` | integer | unset |

## `[terminal]`

| Key | Type | Default |
|---|---|---|
| `terminal.background_lifetime_secs` | integer | unset |
| `terminal.max_background_processes` | integer | unset |
| `terminal.shell` | string, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `timezone` | string, optional | unset |

## `[tools.files]`

| Key | Type | Default |
|---|---|---|
| `tools.files.fuzzy_match` | boolean | unset |
| `tools.files.lint` | table of list of string | unset |
| `tools.files.lint_builtin` | boolean | unset |
| `tools.files.read_dedup` | boolean | unset |
| `tools.files.stale_write_guard` | boolean | unset |

## `[tools.loop_guard]`

| Key | Type | Default |
|---|---|---|
| `tools.loop_guard.enabled` | boolean | unset |
| `tools.loop_guard.stop_after` | integer | unset |
| `tools.loop_guard.warn_after` | integer | unset |
| `tools.loop_guard.window` | integer | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `toolsets` | table of list of string | unset |

## `[updates]`

| Key | Type | Default |
|---|---|---|
| `updates.allow_downgrade` | boolean | `true` |
| `updates.backup` | boolean | `true` |
| `updates.check` | boolean | `true` |
| `updates.interval_hours` | integer | `24` |

## `[vault]`

| Key | Type | Default |
|---|---|---|
| `vault.passphrase_env` | string, optional | unset |

## `[voice]`

| Key | Type | Default |
|---|---|---|
| `voice.auto_tts` | string | unset |
| `voice.command_timeout_seconds` | integer | unset |
| `voice.enabled` | boolean | unset |
| `voice.play_command` | list of string | unset |
| `voice.providers` | table of tables | unset |

## `[voice.providers.<name>]`

| Key | Type | Default |
|---|---|---|
| `voice.providers.<name>.api_key_env` | string, optional | unset |
| `voice.providers.<name>.binary` | string, optional | unset |
| `voice.providers.<name>.convert_command` | list of string | unset |
| `voice.providers.<name>.enabled` | boolean | unset |
| `voice.providers.<name>.endpoint` | string, optional | unset |
| `voice.providers.<name>.format` | string, optional | unset |
| `voice.providers.<name>.kind` | string, optional | unset |
| `voice.providers.<name>.language` | string, optional | unset |
| `voice.providers.<name>.model` | string, optional | unset |
| `voice.providers.<name>.model_path` | string, optional | unset |
| `voice.providers.<name>.options` | table of value | unset |
| `voice.providers.<name>.stt_command` | list of string | unset |
| `voice.providers.<name>.stt_model` | string, optional | unset |
| `voice.providers.<name>.stt_stream_command` | list of string | unset |
| `voice.providers.<name>.tts_command` | list of string | unset |
| `voice.providers.<name>.voice` | string, optional | unset |

## `[voice]`

| Key | Type | Default |
|---|---|---|
| `voice.record_command` | list of string | unset |
| `voice.record_seconds` | integer | unset |
| `voice.record_stop` | string | unset |
| `voice.request_timeout_seconds` | integer | unset |
| `voice.silence_seconds` | integer | unset |
| `voice.speak_replies` | boolean | unset |
| `voice.stream_play_command` | list of string | unset |
| `voice.stream_record_command` | list of string | unset |

## `[voice.stt]`

| Key | Type | Default |
|---|---|---|
| `voice.stt.language` | string, optional | unset |
| `voice.stt.max_file_bytes` | integer | unset |
| `voice.stt.model` | string, optional | unset |
| `voice.stt.prompt` | string, optional | unset |
| `voice.stt.provider` | string, optional | unset |
| `voice.stt.segment_seconds` | integer | unset |
| `voice.stt.streaming` | value | unset |

## `[voice.tts]`

| Key | Type | Default |
|---|---|---|
| `voice.tts.chunk_chars` | integer | unset |
| `voice.tts.format` | string, optional | unset |
| `voice.tts.max_text_length` | integer | unset |
| `voice.tts.model` | string, optional | unset |
| `voice.tts.provider` | string, optional | unset |
| `voice.tts.speed_percent` | integer | unset |
| `voice.tts.stream_chunk_chars` | integer | unset |
| `voice.tts.streaming` | value | unset |
| `voice.tts.voice` | string, optional | unset |

## `[voice]`

| Key | Type | Default |
|---|---|---|
| `voice.voice_messages` | boolean | unset |

## `[voice.wake_word]`

| Key | Type | Default |
|---|---|---|
| `voice.wake_word.command` | list of string | unset |
| `voice.wake_word.enabled` | boolean | unset |
| `voice.wake_word.engine` | string | unset |
| `voice.wake_word.match_text` | string | unset |
| `voice.wake_word.model_dir` | string, optional | unset |
| `voice.wake_word.model_url` | string, optional | unset |
| `voice.wake_word.models` | list of string | unset |
| `voice.wake_word.phrases` | list of string | unset |
| `voice.wake_word.python` | string, optional | unset |
| `voice.wake_word.threshold_percent` | integer | unset |
| `voice.wake_word.timeout_seconds` | integer | unset |
| `voice.wake_word.window_seconds` | integer | unset |

## `[web_extract]`

| Key | Type | Default |
|---|---|---|
| `web_extract.api_key_env` | string, optional | unset |
| `web_extract.endpoint` | string, optional | unset |
| `web_extract.max_chars` | integer | unset |
| `web_extract.max_urls` | integer | unset |
| `web_extract.provider` | one of builtin, firecrawl, tavily, exa, parallel | unset |
| `web_extract.session_summary_input_chars` | integer | unset |
| `web_extract.session_summary_max_conversations` | integer | unset |
| `web_extract.session_summary_max_tokens` | integer | unset |
| `web_extract.summarize` | boolean | unset |
| `web_extract.summarize_input_chars` | integer | unset |
| `web_extract.summarize_over_chars` | integer | unset |
| `web_extract.summary_max_tokens` | integer | unset |
| `web_extract.timeout_secs` | integer | unset |
| `web_extract.x_search_api_key_env` | string, optional | unset |
| `web_extract.x_search_endpoint` | string, optional | unset |
| `web_extract.x_search_model` | string | unset |
| `web_extract.x_search_timeout_secs` | integer | unset |

## `[web_search]`

| Key | Type | Default |
|---|---|---|
| `web_search.api_key_env` | string, optional | unset |
| `web_search.cache_max_entries` | integer, optional | unset |
| `web_search.cache_ttl_secs` | integer, optional | unset |
| `web_search.endpoint` | string, optional | unset |
| `web_search.fallback` | list of one of searxng, brave, tavily, exa, ddg, duckduckgo, firecrawl, parallel, perplexity, keenable, openai, xai, optional | unset |
| `web_search.keyless` | boolean, optional | unset |
| `web_search.max_results` | integer, optional | unset |
| `web_search.model` | string, optional | unset |
| `web_search.provider` | one of searxng, brave, tavily, exa, ddg, duckduckgo, firecrawl, parallel, perplexity, keenable, openai, xai, optional | unset |
| `web_search.timeout_secs` | integer, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `web_search_url` | string, optional | unset |
