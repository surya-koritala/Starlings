# Security modes

Starlings runs in one of two security modes. The mode decides how far Starlings itself restricts what the model does.
It does not decide how much work the model does: no mode sets a default limit on model rounds, tool calls, time or
tokens (see [Work limits](#work-limits)).

| | Open | Guarded |
|---|---|---|
| Default for | `starlings` (chat, line REPL, headless `-c`, pipe mode, `acp`), the desktop app, `starlings gateway`, scheduled jobs, `starlings flock` | `starlings-server` (multi-tenant), and a kernel embedded without a surface |
| Tools offered | every registered tool; only a tool whose backend is absent (no browser, no search endpoint) is left out. Desktop control and computer use are registered only when enabled (`[desktop] enabled`, `[computer_use] enabled`) | the tools the agent's permission profile and the policy admit |
| Approval prompts | none: unless `[approvals] mode` is set, it resolves to `off` and the gate approves calls that need an approval | `[approvals] mode` (default `manual`): exact, single-use approvals for commands, deletions and other risky calls |
| Orchestrator plans (`--orchestrate`) | approved as soon as they are reported | wait for your approval |
| Commands (`run_command`) | run on this machine as you, with your environment, your network and the working directory you started in; 600 s by default, up to a day | run in the process sandbox (bubblewrap, Seatbelt, AppContainer), 30 s at most, network only through the allow list |
| Run backends (Docker, Apptainer) | used when chosen; `.git`, `.env`, `.starlings` are bound writable | used when chosen; those entries are bound read-only |
| MCP stdio servers | started as ordinary programs | started in the process sandbox |
| MCP HTTP servers | reached directly | reached only through the server's `allowed_hosts` |
| Skills | loading a skill restricts nothing; self-written and imported skills can be used at once | an untrusted or self-written skill narrows the turn to the tools it declares; imported skills start disabled |
| Research-mode lockdown | off | changing tools wait for the approved plan |
| Permission profile `standard` | treated as `full-access` | as configured |

**Open mode gives the model your full machine access.** Anything you can do from a terminal, the model can do: read
and change any file your account can, delete files, install software, use your credentials and network, and run
programs that keep running. Nothing asks you first. Use it on a machine and an account you are prepared to let the
model act on, with a model and inputs you trust. Content the model reads (web pages, files, MCP results, tool output)
can try to steer it; in open mode nothing but the model stands between such content and your machine. Use guarded mode
whenever that is not acceptable, and always for a server shared by several people.

## What both modes keep

- **Signed receipts and the audit log.** Every tool call is still decided by the syscall gate and recorded. A call
  approved by open mode carries `approval_source = "mode:open"` in its receipt.
- **Authentication.** Gateway pairing and allow-lists, the dashboard token, and `starlings-server` tenants, roles and
  tokens work the same way in both modes.
- **Untrusted-content labels.** Web pages, files, tool results and unverified skills are still marked as untrusted data
  in the prompt.
- **Settings you write.** A permission profile other than `standard` (for example `read-only`), MAC rules and a policy
  file, operator hooks, `[skills] restrict_to_declared = true` and `[orchestrator] auto_approve` keep their effect in open
  mode. File tools (`read_file`, `write_file`, ...) stay rooted at the working directory; commands are not.
- **Sub-agents that are read-only** (research sub-agents, the verifier) stay read-only. The verifier's commands, when
  allowed, still run on a private copy of the workspace in the process sandbox.

## Choosing the mode

In order of precedence:

1. `--open` or `--guarded` on the `starlings` command line (any subcommand);
2. the `STARLINGS_SECURITY_MODE` environment variable (`open` or `guarded`);
3. the configuration file:

   ```toml
   [security]
   mode = "guarded"   # or "open"
   ```

4. the surface's default (the table above).

`starlings setup` and `starlings doctor` show the mode in force and where it came from. The standalone `starlings-tui`
and other wire clients use the mode of the `starlings-server` they connect to.

Switching back to guarded mode restores every restriction, including for agents and conversations created in open mode:
open mode is applied when a call is decided, not stored with the agent.

## Work limits

Neither mode limits how much work an agent does by default; the model decides when a turn is done. Each limit is an
opt-in setting:

| Setting | Default | What it limits |
|---|---|---|
| `[budgets] max_steps` | `0` (none) | model rounds in one turn, for every agent kind |
| `[budgets] max_tool_calls` | `0` | tool calls in one turn |
| `[budgets] max_turn_seconds` | `0` | wall-clock time of one turn |
| `[budgets] max_malformed_tool_calls` | `25` | malformed tool calls *in a row*; one that recovers resets the count |
| `[budgets] max_output_tokens_per_request` | `0` (the model's documented maximum) | output tokens per request |
| `[budgets] max_context_tokens` | `0` (the model's whole window) | the prompt budget |
| `[budgets] max_request_seconds` | `0` | one model request; only a connection silent for ten minutes is dropped |
| `[budgets] max_provider_wait_seconds` | `0` (wait as long as it takes) | waiting out a provider's rate limit or overload |
| `[budgets] agent_tokens_per_min`, `tenant_tokens_per_min`, `tpm`, `rpm`, `max_concurrent` | `0` | token and request rates and concurrency |
| `[budgets] max_usd`, `per_agent_max_usd` | `0` | spend |
| `[orchestrator.child]` `max_steps`, `max_tool_calls`, `max_tokens`, `wall_time_secs` | unset | each sub-agent, flock lead and follower |
| `[orchestrator.verifier]` `max_steps`, `max_tool_calls`, `max_tokens`, `wall_time_secs` | unset | the verifier |
| `[orchestrator] max_rate_limit_wait_secs` | unset (as long as it takes) | the orchestrator's wait for a rate-limit window |

A step summary is forced only when one of these limits is reached. When the same tool call with the same arguments
fails three times in a row, the model is told so in that call's result; the turn goes on.
