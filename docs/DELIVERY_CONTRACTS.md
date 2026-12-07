# Delivery contracts

Every wire operation declares what a caller may do after an ambiguous outcome
(#316). `Syscall::delivery_contract` is an exhaustive match, so a new
operation does not compile until it is classified, and
`syscall_server::tests::delivery_contracts_cover_every_operation_and_journaled_writes_are_at_most_once`
requires this table to list every operation.

- `read_only`: no durable effect; retry freely.
- `idempotent`: repeating the exact request cannot add a second effect
  (exact, generation-fenced or naturally idempotent state).
- `at_most_once`: never retried automatically. Operations with a caller-stable
  `operation_id` (cluster administration, quorum authority commands and fenced
  agent mutations) are journaled: a retry of a completed id replays the
  recorded outcome, and an ambiguous pending id is refused and must be
  reconciled; it is never executed again. Without an id the outcome of an
  interrupted call is terminal for the caller.
- `at_least_once`: redelivered until acknowledged with receiver-side
  deduplication. No wire operation uses it today.

The side-effect journal for fenced agent mutations is the durable operation
receipt ledger (`cluster_operation_receipts`) held under the destination's
verified fence guard, so a replayed id never crosses a fence handoff into a
second execution.

| Operation | Contract |
|---|---|
| `abort_cluster_member_certificate_rollout` | at_most_once |
| `agent_info` | read_only |
| `approval_rule_revoke` | idempotent |
| `approval_rules_list` | read_only |
| `authenticate` | idempotent |
| `call_tool` | at_most_once |
| `cancel_request` | idempotent |
| `claim_cluster_agent_ownership` | at_most_once |
| `clone_agent` | at_most_once |
| `context_pressure` | read_only |
| `create_agent` | at_most_once |
| `create_storage_backup` | at_most_once |
| `create_tenant` | at_most_once |
| `create_user` | at_most_once |
| `create_user_for_tenant` | at_most_once |
| `delete_generation_checkpoint` | idempotent |
| `delete_snapshot` | idempotent |
| `describe_protocol` | read_only |
| `enforce_storage_backup_retention` | idempotent |
| `erase_data` | idempotent |
| `export_receipt` | read_only |
| `fenced_agent_mutation` | at_most_once |
| `fetch_package` | read_only |
| `finalize_cluster_member_certificate_rollout` | at_most_once |
| `gate_stats` | read_only |
| `get_agent_creation_receipt` | read_only |
| `get_agent_mutation_fence` | read_only |
| `get_agent_status` | read_only |
| `get_authority_principal_registry` | read_only |
| `get_cluster_agent_ownership` | read_only |
| `get_cluster_membership` | read_only |
| `get_cluster_raft_metrics` | read_only |
| `get_cluster_reconfiguration_status` | read_only |
| `hello` | read_only |
| `install_agent_mutation_fence` | idempotent |
| `install_package` | at_most_once |
| `issue_api_key` | at_most_once |
| `issue_api_key_for_tenant` | at_most_once |
| `issue_cluster_join_challenge` | at_most_once |
| `kill_agent` | idempotent |
| `list_agent_mutation_fence_audit` | read_only |
| `list_agents` | read_only |
| `list_api_keys` | read_only |
| `list_api_keys_for_tenant` | read_only |
| `list_cluster_agent_ownership_audit` | read_only |
| `list_cluster_agent_ownerships` | read_only |
| `list_cluster_audit_events` | read_only |
| `list_cluster_authority_audit_events` | read_only |
| `list_cluster_certificate_rollout_audit` | read_only |
| `list_cluster_membership_audit` | read_only |
| `list_generation_checkpoints` | read_only |
| `list_installed_packages` | read_only |
| `list_node_control_audit` | read_only |
| `list_operator_tunable_audit` | read_only |
| `list_operator_tunables` | read_only |
| `list_provider_models` | read_only |
| `list_providers` | read_only |
| `list_receipts` | read_only |
| `list_service_history` | read_only |
| `list_services` | read_only |
| `list_snapshots` | read_only |
| `list_tenants` | read_only |
| `list_users` | read_only |
| `list_users_for_tenant` | read_only |
| `load_package` | at_most_once |
| `memory_consolidate` | at_most_once |
| `memory_delete` | at_most_once |
| `memory_query` | read_only |
| `memory_reindex` | idempotent |
| `memory_store` | at_most_once |
| `memory_update` | at_most_once |
| `metrics` | read_only |
| `node_info` | read_only |
| `operator_snapshot` | read_only |
| `pause_agent` | idempotent |
| `ping` | read_only |
| `prepare_cluster_member_certificate_rollout` | at_most_once |
| `propose_cluster_trust_change` | at_most_once |
| `propose_cluster_voter_change` | at_most_once |
| `prove_node_identity` | read_only |
| `publish_package` | at_most_once |
| `qualification_probe` | at_most_once |
| `receipt_public_key` | read_only |
| `register_cluster_member` | at_most_once |
| `release_cluster_agent_ownership` | at_most_once |
| `reload_services` | idempotent |
| `remove_package` | idempotent |
| `remove_package_exact` | idempotent |
| `renew_cluster_agent_ownership` | at_most_once |
| `restart_service` | at_most_once |
| `restore_snapshot` | at_most_once |
| `resume_agent` | idempotent |
| `resume_generation_checkpoint` | at_most_once |
| `retire_agent_mutation_fence` | idempotent |
| `revoke_api_key` | idempotent |
| `revoke_package_key` | idempotent |
| `revoke_tenant` | idempotent |
| `revoke_user` | idempotent |
| `rollback_operator_tunable` | idempotent |
| `rollback_package` | idempotent |
| `rollback_package_exact` | idempotent |
| `run_installed_package` | at_most_once |
| `search_packages` | read_only |
| `send_message` | at_most_once |
| `send_message_stream` | at_most_once |
| `server_request_answer` | at_most_once |
| `set_cluster_member_state` | at_most_once |
| `set_node_availability` | idempotent |
| `set_node_profile` | idempotent |
| `set_operator_tunable` | idempotent |
| `snapshot_context` | at_most_once |
| `start_service` | idempotent |
| `stop_agent` | idempotent |
| `stop_service` | idempotent |
| `storage_backup_status` | read_only |
| `storage_data_inventory` | read_only |
| `storage_delete` | idempotent |
| `storage_get` | read_only |
| `storage_list` | at_most_once |
| `storage_put` | idempotent |
| `submit_signed_authority_command` | at_most_once |
| `thread_checkpoints_list` | read_only |
| `thread_compact` | at_most_once |
| `thread_dry_run_tool` | read_only |
| `thread_files_list` | read_only |
| `thread_files_read` | read_only |
| `thread_fork` | at_most_once |
| `thread_list` | read_only |
| `thread_resume` | idempotent |
| `thread_rewind` | at_most_once |
| `thread_skill_set` | idempotent |
| `thread_skills_list` | read_only |
| `thread_start` | at_most_once |
| `thread_undo` | at_most_once |
| `trust_package_key` | idempotent |
| `turn_attach` | read_only |
| `turn_interrupt` | idempotent |
| `turn_start` | at_most_once |
| `turn_status` | read_only |
| `turn_steer` | at_most_once |
| `vfs_close` | idempotent |
| `vfs_dup_data` | at_most_once |
| `vfs_dup_workspace` | at_most_once |
| `vfs_invoke` | at_most_once |
| `vfs_list_data` | read_only |
| `vfs_list_workspace` | read_only |
| `vfs_mount` | idempotent |
| `vfs_mount_entries` | read_only |
| `vfs_mounts` | read_only |
| `vfs_namespace_mounts` | read_only |
| `vfs_open` | at_most_once |
| `vfs_open_at` | at_most_once |
| `vfs_open_data` | at_most_once |
| `vfs_open_workspace` | at_most_once |
| `vfs_read_data` | read_only |
| `vfs_read_workspace` | read_only |
| `vfs_stat_data` | read_only |
| `vfs_stat_workspace` | read_only |
| `vfs_unmount` | idempotent |
| `vfs_workspace_mounts` | read_only |
| `vfs_write_data` | at_most_once |
| `vfs_write_workspace` | at_most_once |
| `wait_agent` | read_only |
| `yank_package` | idempotent |
