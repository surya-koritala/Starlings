# Capability status

<!-- Generated from docs/capabilities.toml. Do not edit by hand:
     run `STARLINGS_UPDATE_CAPABILITIES=1 cargo test --package integration-tests capability_registry`. -->

The maturity of every capability, copied from [capabilities.toml](capabilities.toml),
the only authority. The tiers, lowest first: `scaffolded`, `unit-tested`,
`integrated`, `public-api-e2e`, `production-qualified`. Each row's `limitations`
in the registry says what is not yet proven.

| Capability | Title | Maturity | Release |
| --- | --- | --- | --- |
| `durable-agent-cloning` | Durable copy-on-write execution branches | public-api-e2e | v0.4 |
| `orchestrator-harness` | User-space orchestrator with a kernel-enforced approval boundary | integrated | v1.0 |
| `conversation-protocol` | Conversation protocol: threads, turns, items and server requests, with an ACP agent | integrated | v1.0 |
| `rust-coding-userland` | Bounded repository maintenance with speculative execution branches | integrated | v1.0 |
| `claim-integrity` | Capability claim integrity | public-api-e2e | v0.4 |
| `tenant-authorization` | Tenant ownership and RBAC | public-api-e2e | v0.4 |
| `tool-governance` | Tool capability, MAC, and policy enforcement | public-api-e2e | v0.4 |
| `resource-accounting` | Resource accounting, quotas, and pricing | integrated | v0.4 |
| `quality-gates` | Cross-platform CI and release gates | production-qualified | v0.4 |
| `sandbox-isolation` | Agent sandbox policy and capability-mediated I/O | public-api-e2e | v0.5 |
| `agent-lifecycle` | Coordinated agent lifecycle and cleanup | production-qualified | v0.5 |
| `turn-checkpoints` | Durable mid-generation pause and resume | production-qualified | v0.5 |
| `scheduling-admission` | Scheduling and resource admission | production-qualified | v0.5 |
| `context-pressure` | Durable context spill and pressure handling | production-qualified | v0.5 |
| `syscall-vfs` | Coherent public syscall ABI; experimental VFS disposition | production-qualified | v0.6 |
| `operator-control` | Live authenticated operator control and introspection | production-qualified | v0.6 |
| `init-supervisor` | Durable init and service supervision | production-qualified | v0.6 |
| `package-trust` | Signed package supply chain and durable registry | production-qualified | v0.6 |
| `llm-memory-backends` | LLM adapters, model registry, and retrieval memory | public-api-e2e | v0.6 |
| `wire-protocol` | Versioned wire protocol, Rust SDK, and MCP | public-api-e2e | v0.9 |
| `distributed-control-plane` | Distributed ownership, consistency, and trust | integrated | v0.9 |
| `durable-state` | Durability, migrations, backup, restore, and deletion | integrated | v0.9 |
| `resource-providers` | Filesystem, network, application, browser, and peripheral providers | integrated | v0.9 |
| `production-operations` | SLOs, tracing, alerting, load, and chaos qualification | unit-tested | v0.9 |
| `operator-clients` | CLI, TUI, and desktop operator clients | integrated | v0.9 |
| `secondary-modules` | Secondary modules and integrations | unit-tested | v0.9 |
| `release-governance` | Independent security review and v1 release governance | scaffolded | v1.0 |
| `tool-vfs` | Agent-owned governed VFS handles | integrated | v1.0 |
| `computer-use` | Isolated computer-use display provider | integrated | v1.0 |
