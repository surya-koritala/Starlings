# Configuration reference

<!-- Generated from the configuration structs by `cargo test -p starlings-cli --test config_reference`; regenerate with STARLINGS_UPDATE_CONFIG_REFERENCE=1. Do not edit by hand. -->

Every key of the configuration file (`starlings config path` prints where it is) with its
type and default. Read one with `starlings config get KEY`, change one with
`starlings config set KEY VALUE`, or open the file with `starlings config edit`.
`starlings config list` shows the values in effect. In a key, `<name>` is a name you
choose and `[]` marks the entries of a list of tables (`[[table]]` in the file).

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
| `browser.denied_hosts` | list of string | `[]` |
| `browser.enabled` | boolean | `false` |
| `browser.executable` | string, optional | unset |
| `browser.idle_timeout_secs` | integer | `300` |
| `browser.no_sandbox` | boolean | `false` |

## `[budgets]`

| Key | Type | Default |
|---|---|---|
| `budgets.agent_tokens_per_min` | integer | `1200000` |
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
| `budgets.global_max_context_storage_bytes` | integer | `2147483648` |
| `budgets.global_max_context_tokens` | integer | `8388608` |
| `budgets.max_concurrent` | integer | `3` |
| `budgets.max_concurrent_tool_calls` | integer | `0` |
| `budgets.max_context_storage_bytes` | integer | `67108864` |
| `budgets.max_context_tokens` | integer | `0` |
| `budgets.max_malformed_tool_calls` | integer | `3` |
| `budgets.max_output_tokens_per_request` | integer | `4096` |
| `budgets.max_steps` | integer | `10` |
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
| `budgets.rpm` | integer | `60` |
| `budgets.summarize_on_budget_stop` | boolean | `true` |
| `budgets.tenant_max_context_storage_bytes` | integer | `536870912` |
| `budgets.tenant_max_context_tokens` | integer | `2097152` |
| `budgets.tenant_tokens_per_min` | integer | `0` |
| `budgets.tpm` | integer | `3600000` |
| `budgets.usd_per_1k_tokens` | number | `0.0` |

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

## Top level

| Key | Type | Default |
|---|---|---|
| `hooks` | list of tables | unset |

## `[hooks[]]`

| Key | Type | Default |
|---|---|---|
| `hooks[].command` | list of string | unset |
| `hooks[].event` | one of pre_tool_use, post_tool_use, turn_end, session_start | unset |
| `hooks[].name` | string, optional | unset |
| `hooks[].read_only_paths` | list of string | unset |
| `hooks[].timeout_ms` | integer | unset |
| `hooks[].tool` | string, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `huggingface_api_mode` | one of text-generation, chat-completions | `"text-generation"` |
| `huggingface_base_url` | string, optional | unset |
| `llm_provider` | string | `""` |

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
| `mcp.call_timeout_secs` | integer | `60` |
| `mcp.lazy` | boolean | `true` |
| `mcp.max_restarts` | integer | `3` |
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
| `mcp.servers[].enabled` | boolean | unset |
| `mcp.servers[].env` | list of string | unset |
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
| `mcp.servers[].transport` | one of stdio, http | unset |
| `mcp.servers[].trust_read_only_hints` | boolean | unset |
| `mcp.servers[].url` | string, optional | unset |

## `[memory]`

| Key | Type | Default |
|---|---|---|
| `memory.auto_store_responses` | boolean | `false` |
| `memory.consolidation_interval_secs` | integer | `0` |
| `memory.consolidation_max_judge_calls` | integer | `20` |
| `memory.prompt_max_entries` | integer | `8` |
| `memory.prompt_token_budget` | integer | `1024` |
| `memory.recall_each_turn` | boolean | `false` |
| `memory.review_interval_turns` | integer | `10` |

## `[models]`

| Key | Type | Default |
|---|---|---|
| `models.auxiliary` | string, optional | unset |
| `models.compaction` | string, optional | unset |
| `models.flock_follower` | string, optional | unset |
| `models.flock_lead` | string, optional | unset |
| `models.subagent` | string, optional | unset |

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

## `[project_instructions]`

| Key | Type | Default |
|---|---|---|
| `project_instructions.enabled` | boolean | `true` |
| `project_instructions.max_bytes` | integer | `32768` |

## `[provider]`

| Key | Type | Default |
|---|---|---|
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
| `provider.max_offered_tools` | integer | `25` |
| `provider.max_output_tokens` | integer, optional | unset |

## `[provider.openrouter]`

| Key | Type | Default |
|---|---|---|
| `provider.openrouter.allow_fallbacks` | boolean, optional | unset |
| `provider.openrouter.data_collection` | string, optional | unset |
| `provider.openrouter.ignore` | list of string | unset |
| `provider.openrouter.models` | list of string | unset |
| `provider.openrouter.only` | list of string | unset |
| `provider.openrouter.order` | list of string | unset |
| `provider.openrouter.require_parameters` | boolean, optional | unset |
| `provider.openrouter.sort` | string, optional | unset |

## `[provider]`

| Key | Type | Default |
|---|---|---|
| `provider.project` | string, optional | unset |
| `provider.prompt_caching` | boolean | `true` |
| `provider.reasoning_effort` | one of low, medium, high, optional | unset |
| `provider.region` | string, optional | unset |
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
| `run.disabled_tools` | list of string | `[]` |
| `run.pass_session_id` | boolean | `false` |
| `run.prefill_messages_file` | string, optional | unset |
| `run.profile_file` | string, optional | unset |
| `run.skills` | list of string | `[]` |
| `run.source` | string | `"cli"` |
| `run.toolsets` | list of string | `[]` |
| `run.usage_file` | string, optional | unset |
| `run.worktree` | boolean | `false` |
| `run.yolo` | boolean | `false` |

## `[sandbox]`

| Key | Type | Default |
|---|---|---|
| `sandbox.allowed_network_hosts` | list of string | `[]` |
| `sandbox.allowed_ports` | list of integer | `[]` |
| `sandbox.bwrap_path` | string, optional | unset |

## `[sandbox.contained_commands]`

| Key | Type | Default |
|---|---|---|
| `sandbox.contained_commands.approve` | boolean | `true` |
| `sandbox.contained_commands.workspaces` | list of string | `[]` |

## `[sandbox]`

| Key | Type | Default |
|---|---|---|
| `sandbox.denied_network_hosts` | list of string | `[]` |

## `[sandbox.escalation]`

| Key | Type | Default |
|---|---|---|
| `sandbox.escalation.network_hosts` | list of string | `[]` |
| `sandbox.escalation.writable_roots` | list of string | `[]` |

## `[sandbox]`

| Key | Type | Default |
|---|---|---|
| `sandbox.forwarder_path` | string, optional | unset |
| `sandbox.isolation` | one of auto, filesystem, process, ssh | `"auto"` |
| `sandbox.readonly_paths` | list of string | `[]` |

## `[sandbox.ssh]`

| Key | Type | Default |
|---|---|---|
| `sandbox.ssh.allowed_hosts` | list of string | unset |
| `sandbox.ssh.host` | string | unset |
| `sandbox.ssh.identity_file` | string, optional | unset |
| `sandbox.ssh.known_hosts_file` | string, optional | unset |
| `sandbox.ssh.port` | integer, optional | unset |
| `sandbox.ssh.remote_dir` | string, optional | unset |
| `sandbox.ssh.ssh_path` | string, optional | unset |
| `sandbox.ssh.timeout_secs` | integer, optional | unset |
| `sandbox.ssh.user` | string, optional | unset |

## `[sandbox]`

| Key | Type | Default |
|---|---|---|
| `sandbox.supervisor_path` | string, optional | unset |
| `sandbox.workspace_root` | string, optional | unset |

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
| `skills.enabled` | boolean | `true` |
| `skills.offer_propose` | boolean | `false` |
| `skills.prompt_max_skills` | integer | `32` |
| `skills.prompt_token_budget` | integer | `1024` |
| `skills.restrict_to_declared` | boolean, optional | unset |
| `skills.review_tool_calls` | integer | `10` |
| `skills.stale_after_days` | integer | `14` |
| `skills.starter` | boolean | `true` |

## `[storage_encryption]`

| Key | Type | Default |
|---|---|---|
| `storage_encryption.key_path` | string, optional | unset |
| `storage_encryption.required` | boolean | `false` |
| `storage_encryption.retired_key_paths` | list of string | `[]` |

## Top level

| Key | Type | Default |
|---|---|---|
| `timezone` | string, optional | unset |
| `toolsets` | table of list of string | unset |

## `[updates]`

| Key | Type | Default |
|---|---|---|
| `updates.allow_downgrade` | boolean | `true` |
| `updates.backup` | boolean | `true` |
| `updates.check` | boolean | `true` |
| `updates.interval_hours` | integer | `24` |

## `[web_search]`

| Key | Type | Default |
|---|---|---|
| `web_search.api_key_env` | string, optional | unset |
| `web_search.endpoint` | string, optional | unset |
| `web_search.max_results` | integer, optional | unset |
| `web_search.provider` | one of searxng, brave, tavily, exa | unset |
| `web_search.timeout_secs` | integer, optional | unset |

## Top level

| Key | Type | Default |
|---|---|---|
| `web_search_url` | string, optional | unset |
