# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability, please report it privately:

1. **Do NOT** open a public issue, discussion or pull request.
2. Use GitHub private vulnerability reporting:
   <https://github.com/surya-koritala/Starlings/security/advisories/new>.
3. Include: a description, steps to reproduce, the affected version or commit,
   and the impact you expect.

## Response targets

> **Owner decision (proposed).** These targets were proposed on 2026-12-06 and
> take effect when the owner approves them (#369).

| Severity (CVSS v4) | First response | Triage decision | Fix released |
| --- | --- | --- | --- |
| Critical (9.0-10.0) | 2 days | 5 days | 14 days |
| High (7.0-8.9) | 2 days | 7 days | 30 days |
| Medium (4.0-6.9) | 5 days | 14 days | 90 days |
| Low (0.1-3.9) | 5 days | 30 days | next scheduled release |

Days are calendar days from the report. The triage decision says whether the
report is accepted, its severity, and the affected versions. If a fix target
cannot be met, the reporter is told why and given a new date.

## Supported versions

Security fixes go to the supported versions below. The support window (18
months on the 1.0 line, security fixes for 24 months, both from the v1.0.0
release date) and the other promises behind this table are in
[docs/SUPPORT_POLICY.md](docs/SUPPORT_POLICY.md); the two tables must match.

| Version | Security fixes | Other fixes |
| --- | --- | --- |
| `main` | Yes | Yes |
| Latest 0.x release | Yes | Yes |
| Older 0.x releases | No | No |
| 1.x (after 1.0.0) | 24 months from the v1.0.0 release date | 18 months from the v1.0.0 release date |

## Coordinated disclosure

- Embargo: we ask reporters to keep a report private until a fix is released or
  **90 days** after the report, whichever comes first. We may agree a shorter
  embargo for a vulnerability under active exploitation, or a longer one when a
  fix needs a coordinated release with others.
- Advisories: every accepted vulnerability in a released version gets a GitHub
  Security Advisory (GHSA) published with the fix, crediting the reporter
  unless they ask otherwise. We request a CVE through that advisory for every
  accepted vulnerability of medium severity or higher.
- Safe harbour: we will not pursue or support legal action against anyone who
  researches and reports in good faith under this policy: who avoids privacy
  violations, data destruction and service disruption, tests only against
  systems they own or are allowed to test, and gives us the time above to fix
  the problem. If in doubt, ask through the private reporting channel first.

## Security Considerations

### API Keys
- Provider credentials may come from process environment variables or local
  configuration, depending on the entry point.
- `config.toml` and `.env` files are git-ignored, but local configuration is not
  an encrypted credential vault. Production credential brokering, at-rest
  encryption, and rotation remain open roadmap work.
- Code must not deliberately log credentials. Redaction and leakage resistance
  are CI/review requirements, not an independently audited guarantee yet.

### Agent Sandbox
- Every live agent receives a mandatory sandbox identity. Non-trusted
  filesystem operations execute relative to a kernel-owned workspace directory
  capability with private ownership and byte quotas; providers do not reopen
  authorized host path strings.
- HTTP egress is allowlisted, DNS answers are rejected if any address is
  non-public, validated addresses are pinned for the connection, ambient
  proxies and redirects are disabled, and only default HTTP(S) ports are used.
- Native process mode, direct host MCP launch, and unisolated browser execution
  fail closed. Linux container mode requires a rootless daemon and a locally
  verified digest-pinned image with hardened run flags. The protected extended
  security workflow exercises capability removal, read-only root, network
  denial, cancellation cleanup, and crash-orphan reconciliation against a live
  rootless daemon.
- macOS and Windows process/container isolation, untrusted browser/peripheral
  execution, and outbound MCP children are explicitly unsupported and fail
  closed. The project claims the narrower support contract documented in
  [docs/SANDBOX_QUALIFICATION.md](docs/SANDBOX_QUALIFICATION.md), not universal
  host isolation. Independent penetration testing remains a v1 gate in #127.
- High-risk operations require the capabilities/approval declared by the tool
  contract; an explicitly trusted operator profile can carry broader authority.

### Permissions
- Default profile is "standard" (read/write, no destructive ops)
- Governed tool decisions are audit-logged with timestamps
- Permission elevation requires user approval

### WASM Modules
- The standalone Wasmtime module prototype is explicitly deferred from the v1
  runtime. It is not registered by `AgentKernelImpl` or exposed by the public
  wire API.
- Fuel/trap handling and basic manifest validation exist, but modules are
  unsigned and experimental host imports do not pass through the kernel gate or
  sandbox. Do not load untrusted Wasm modules.
# Threat model

The tool-execution trust boundaries, attacker classes, and required controls are
documented in [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).
