# Hooks

A hook is an operator-configured program that the kernel runs at a fixed
point of an agent's turn. Hooks are the kernel's analogue of Linux Security
Module hooks and audit hooks in the syscall path, with the decision made by a
user-space program the way a `seccomp` user-notification supervisor makes it.
The code is `crates/kernel/src/hooks.rs`.

A hook can only take away. It can deny a tool call; it can never approve one,
skip a gate stage, or widen a capability, a MAC rule, a namespace or a
sandbox.

## Events

There are 48 events. `starlings hooks events` prints this table from the
code. Every event also carries `event`, `hook`, `agent_id` and `thread_id`.
Text fields are cut at 16 KiB. A "-" in the last column means the event is
observe-only: its reply is recorded and otherwise ignored.

| Event | Family | When it runs | Event fields | What the reply can do |
|---|---|---|---|---|
| `pre_tool_use` | tool | After the gate's earlier stages admitted a tool call, before approval is asked for. | `tool`, `arguments`, `call_id` | Deny (fails closed) |
| `tool_start` | tool | A tool call the model asked for is starting, before the gate decides. | `tool`, `call_id`, `arguments` | - |
| `post_tool_use` | tool | After an admitted tool call ran (not for denied calls or dry-run rehearsals). | `tool`, `arguments`, `call_id`, `result`, `failure` | Add a note |
| `tool_error` | tool | A tool call was refused or failed. | `tool`, `call_id`, `executed`, `failure`, `result` | - |
| `pre_llm_call` | model | Before the model is asked for the next step of a turn. | `provider`, `model`, `messages`, `tools` (counts) | - |
| `post_llm_call` | model | The model answered a step. | `provider`, `model`, `input_tokens`, `output_tokens`, `cached_tokens`, `tool_calls`, `attempts`, `latency_ms`, `content` | - |
| `llm_error` | model | A model call failed after its retries. | `provider`, `model`, `error` | - |
| `pre_provider_request` | model | Before each request to a provider, retries included. | `provider`, `model`, `messages`, `tools`, `estimated_input_tokens` | - |
| `post_provider_request` | model | A provider answered a request. | `provider`, `model`, `latency_ms`, `input_tokens`, `output_tokens`, `tool_calls` | - |
| `provider_request_error` | model | A request to a provider failed. | `provider`, `model`, `latency_ms`, `error`, `transient` | - |
| `pre_auxiliary_call` | model | Before a summary call (context compaction, the closing summary at a work limit). | as `pre_llm_call` | - |
| `post_auxiliary_call` | model | A summary call answered or failed. | as `post_llm_call`, or `error` | - |
| `rate_limited` | model | A turn is waiting for its token window. | `reason`, `retry_at_unix_ms` | - |
| `stream_start` | stream | The first text of a reply arrived. | `model` | - |
| `stream_delta` | stream | A piece of reply text arrived. One run per piece: prefer a `url` hook. | `text` | - |
| `stream_end` | stream | A streamed reply ended. | `characters`, `ok` | - |
| `user_prompt_submit` | turn | A user message was submitted, before the turn starts. | `prompt` | Deny, or add context |
| `turn_start` | turn | A turn starts. | `images` | - |
| `turn_end` | turn | A turn finished, normally or with an error (not when it pauses). | `outcome`, `tool_calls` | - |
| `turn_paused` | turn | A turn paused for an answer or an approval. | `tool_calls` | - |
| `turn_resumed` | turn | A paused turn continues. | `tool_calls` | - |
| `turn_interrupted` | turn | A turn was cancelled. | `tool_calls` | - |
| `steering_applied` | turn | A message sent during a turn reached the model. | `message` | - |
| `session_start` | session | Before the first turn of a conversation. | - | - |
| `session_open` | session | A client created or opened a conversation. | `created`, `title` | - |
| `session_end` | session | A conversation's agent was stopped. | `how` | - |
| `session_reset` | session | `/new` (or `/clear`) replaced the conversation with a new one. | `new_thread_id` | - |
| `session_fork` | session | A conversation was forked. | `child_id` | - |
| `session_delete` | session | A conversation's agent was killed. | `how` | - |
| `pre_compact` | context | The conversation is over its budget (or `/compress` was used) and is about to be compacted. | `active_tokens`, `budget_tokens`, `messages`, `manual` | - |
| `post_compact` | context | Messages were moved out of the active conversation. | `active_tokens`, `budget_tokens`, `evicted_messages`, `spill_key` | - |
| `approval_requested` | approval | A tool call is waiting for an approval. | `tool`, `call_id`, `arguments` | - |
| `approval_resolved` | approval | An approval was answered. | `call_id`, `approved` | - |
| `question_asked` | approval | The agent asked the user a question. | `question_id`, `question`, `choices` | - |
| `question_answered` | approval | A question was answered. | `question_id`, `answer` | - |
| `subagent_start` | subagent | A sub-agent or verifier was started (`agent_id` is the parent). | `child_id`, `name`, `read_only`, `verifier` | - |
| `subagent_stop` | subagent | A sub-agent was stopped or killed (`agent_id` is the parent). | `child_id`, `how` | - |
| `skill_loaded` | skill | A skill was loaded into a turn. | `skill`, `restricted` | - |
| `memory_write` | memory | A memory entry was stored, updated or deleted by the agent. | `tool`, `call_id`, `result` | - |
| `gateway_startup` | gateway | `starlings gateway` started. | `platforms` | - |
| `pre_gateway_dispatch` | gateway | A message arrived from a chat platform, before pairing, the allow-list and dispatch. | `platform`, `chat`, `user`, `text`, `attachments` | Deny (the message is dropped) |
| `post_gateway_admission` | gateway | A gateway message passed pairing and the allow-list. | `platform`, `chat`, `user`, `owner`, `command` | - |
| `gateway_message_sent` | gateway | The gateway sent a text reply. | `platform`, `chat`, `text` | - |
| `job_run` | gateway | A scheduled job ran. | `job_id`, `prompt`, `status`, `result` | - |
| `task_claimed` | task | A board task was claimed. | - | - |
| `task_completed` | task | A board task was completed. | - | - |
| `task_blocked` | task | A board task was blocked. | - | - |
| `pre_transcription` | voice | Before an audio file is transcribed. | - | - |

`task_claimed`, `task_completed`, `task_blocked` and `pre_transcription` are
accepted in configuration, but this release has no task board and no
transcription step, so nothing fires them yet.

Gateway events and `job_run` belong to no agent: `agent_id` is the nil id and
a command hook gets an empty scratch workspace.

### Which hooks a turn waits for

A turn waits for the hooks whose reply is used (`pre_tool_use`,
`post_tool_use`, `user_prompt_submit`, `pre_gateway_dispatch`) and, by
default, for `turn_end` and `session_start`. Every other event's hooks run in
the background, in order, so a slow observer does not slow a turn. Set
`blocking = true` on a hook to make the turn wait for it (its run is then
listed in the run receipt), or `blocking = false` on a `turn_end` or
`session_start` hook to stop waiting. `approval_resolved`,
`question_answered` and `skill_loaded` always run in the background.

With no hook configured for an event, firing it costs one lock read and one
bit test; the event's fields are not built.

### Events that can refuse

`pre_tool_use` is the only event on the gate and the only one that fails
closed. `user_prompt_submit` and `pre_gateway_dispatch` can refuse with
`{"decision":"deny","reason":"..."}`: the turn is not started (the caller
gets the reason) or the message is dropped. A failed hook on these two
events is ignored unless the hook sets `fail_closed = true`. A
`user_prompt_submit` hook may also reply `{"context":"..."}` (at most 1 KiB),
which is appended to the user's message as
`[hook note from '<name>'; added by an operator hook, not written by the user]`.
No reply to any event approves a tool call, grants a capability or skips a
gate stage.

## Where `pre_tool_use` sits in the gate

Every executable call goes through `ToolRegistry::authorize_and_acquire_call`.
With hooks installed it does this:

1. Prepare the call: declaration lookup, namespace visibility, resource
   extraction.
2. Evaluate the gate's decision function **without side effects** (the same
   function dry runs use): namespace, run mode, skill scope, capability, MAC,
   approval, cgroup membership.
3. Only if that verdict is "allow" or "needs approval" (so every stage before
   approval admits the call) run the matching `pre_tool_use` hooks. A denial
   ends the call here with `GateDenial::HookDenied` ("tool 'x' denied by hook
   'h': reason (EPERM)"). The user is never asked to approve a call a hook
   denied, and a call an earlier stage refuses never reaches a hook.
4. Run the full gate, every stage including approval and slot admission,
   exactly as without hooks.

Because step 4 always runs, a hook's "allow" changes nothing: an approval is
still required and still single-use, and a state change between steps 2 and 4
is still caught by the gate. When a call needs approval and the user approves
it, the call is made again and the hooks run again; no hook verdict is
cached. Dry-run turns and `dry_run_call` do not run hooks.

Hook denials are counted with the MAC denials in the gate statistics
(`denied_mac`).

## Configuration

```toml
# Operator hooks, in the configuration file. Run in order; the first
# pre_tool_use denial wins.
[[hooks]]
name = "no-force-push"              # optional; default "operator-<index>"
event = "pre_tool_use"
tool = "run_command"                # optional: exact name, or "*" wildcards,
                                    # e.g. "mcp__github__*"; matches the name only
command = ["/usr/local/libexec/starlings-policy", "--strict"]
timeout_ms = 5000                   # default 5000, at most 30000
read_only_paths = ["/etc/starlings/policy"]   # optional extra read-only binds

[[hooks]]
event = "turn_end"
command = ["logger-hook"]           # a bare name is looked up on the sandbox PATH

[[hooks]]
event = "post_llm_call"
url = "https://hooks.example.com/starlings"   # instead of command: POST the event as JSON
headers = { Authorization = "Bearer ..." }    # optional
blocking = false                    # optional; see "Which hooks a turn waits for"

[[hooks]]
event = "user_prompt_submit"
command = ["/usr/local/libexec/prompt-policy"]
fail_closed = true                  # optional, for the two refusing events

# Also honour hooks declared by the agent's workspace. Off by default.
allow_workspace_hooks = false
```

| Key | Meaning | Default |
|---|---|---|
| `event` | One of the events above. | required |
| `name` | Name in receipts, the audit log and denial messages. | `operator-<index>` |
| `tool` | Tool-name matcher for `pre_tool_use`, `tool_start`, `post_tool_use`, `tool_error`, `approval_requested`. | every tool |
| `command` | Program and arguments, run by argv in the process sandbox. | one of `command`, `url` |
| `url` | `http://` or `https://` address; the event is sent as a JSON `POST` and the reply body is read like a program's output (an empty body or a 204 is "nothing to say"; any non-2xx status is a failure). Sent by the kernel itself, so it works on every platform. Operator hooks only. | - |
| `headers` | Extra request headers of a `url` hook. | none |
| `timeout_ms` | Time limit, 1 to 30000. | 5000 |
| `blocking` | Whether the turn waits for the hook. | per event |
| `fail_closed` | For `user_prompt_submit` and `pre_gateway_dispatch`: a failed hook refuses. | false |
| `read_only_paths` | Extra read-only host paths for a `command`. | none |
| `rewrite` | For `pre_tool_use` and `post_tool_use`: the hook may change the call's arguments or its result (see "Rewriting calls"). Not for workspace hooks. | false |

`hooks_auto_reload` (top level, default `true`): a running `starlings`,
`starlings-server`, gateway, `serve` or dashboard re-reads `[[hooks]]` (and
`[mcp]`) when the configuration file changes, so an added, edited or revoked
hook takes effect within seconds. Plugin hooks are kept across a reload.

At most 256 hooks may be configured.

## Commands

```
starlings hooks list            # the configured hooks (--json)
starlings hooks events          # every event, its family and what a reply can do
starlings hooks test EVENT [--tool NAME] [--payload JSON]
                                # run the hooks of EVENT now and show each reply
starlings hooks doctor          # check that every hook is valid and can run
starlings hooks revoke HOOK [--workspace DIR]
                                # remove the hooks named HOOK (or with that command or URL)
```

`test` runs the hooks against a scratch data directory with the
configuration's sandbox settings and waits for each, whatever its `blocking`
setting; nothing is decided from the replies. It exits 1 when a hook failed.
`/hooks` in the chat lists the configured hooks. `revoke` removes every
`[[hooks]]` entry whose name, command (whole, or its program) or URL is
HOOK from the configuration file, or with `--workspace DIR` from
`DIR/.starlings/hooks.toml`; it exits 1 when nothing matched. Running
processes drop a revoked hook within seconds (`hooks_auto_reload`).

An operator hook's program is an absolute path (bound read-only into the
sandbox) or a bare name found on the sandbox `PATH` (`/usr/bin`, `/bin`, …).
The configuration is validated when the kernel starts; an invalid hook stops
start-up. In-process callers use `AgentKernelImpl::configure_hooks(&specs,
allow_workspace_hooks)`.

### Workspace hooks

A workspace may declare hooks in `.starlings/hooks.toml` with the same
`[[hooks]]` tables. A repository is untrusted content, so these are read only
when the operator sets `allow_workspace_hooks = true`; with the default they
are never read. Workspace hooks run after the operator's, may name a program
by a path relative to the workspace, and cannot ask for `read_only_paths`.
The file is refused if `.starlings` or the file is a symbolic link or the
file is larger than 64 KiB. If the file is invalid, `pre_tool_use` fails
closed (every call is denied with the reason) and the other events record an
error.

## The protocol

The event is one JSON object on standard input:

```json
{
  "event": "pre_tool_use",
  "hook": "no-force-push",
  "tool": "run_command",
  "arguments": {"command": "git", "args": ["push", "--force"]},
  "agent_id": "0f8c…",
  "thread_id": "conversation id",
  "call_id": "call_1"
}
```

`arguments` are shown with secret values replaced by digests, exactly as
observers see them. `post_tool_use` adds `result` (at most 16 KiB) and
`failure`; `turn_end` adds `outcome` (`completed` or `error`) and
`tool_calls`. Nothing else, and no environment, is passed.

The reply is one JSON object on standard output:

| Event | Reply |
|---|---|
| `pre_tool_use` | `{"decision":"allow"}` or `{"decision":"deny","reason":"..."}` (reason at most 512 bytes); a `rewrite` hook may add `"arguments": {...}` to an allow |
| `post_tool_use` | `{}` or `{"note":"..."}` (note at most 1 KiB); a `rewrite` hook may reply `{"result":"..."}` (at most 16 KiB) |
| `user_prompt_submit` | `{}`, `{"context":"..."}` or `{"decision":"deny","reason":"..."}` |
| `pre_gateway_dispatch` | `{}` or `{"decision":"deny","reason":"..."}` |
| every other event | any JSON object, or nothing |

A note is appended to the tool result as
`[hook note from '<name>'; added by an operator hook, not part of the tool output]`
followed by the note.

### Rewriting calls

A hook with `rewrite = true` (an operator hook, or a plugin hook declared
with `rewrite = true` in `plugin.toml`) may change a call in both
directions. The event carries `"may_rewrite": true`.

- **Before** (`pre_tool_use`): `{"decision":"allow","arguments":{...}}`
  replaces the arguments of a model's tool call. Later hooks see the new
  arguments. The conversation keeps the call as rewritten, so the approval
  prompt, a resumed turn and the receipt show what will run, and the
  rewritten call goes through the whole gate again (namespace, capability,
  MAC, its own approval, slots): an approval of the original arguments does
  not cover it. A hook sees secret values as digests; a field it returns
  unchanged keeps its real value. Rewrites apply to tool calls made in agent
  turns; calls over the syscall wire or MCP only get the hooks' verdicts.
- **After** (`post_tool_use`): `{"result":"..."}` replaces the result the
  model sees, followed by `[result rewritten by a post_tool_use hook]`.
  Later hooks see the new result.

A hook without `rewrite` that replies with `arguments` fails closed (the
call is denied); one that replies with `result` is recorded as an error and
ignored. A receipt marks a run that changed something with the outcome
`rewrite`.

### Failures

| Failure | `pre_tool_use` | Other events |
|---|---|---|
| Timeout | Call denied | Recorded, ignored |
| Non-zero exit or killed | Call denied | Recorded, ignored |
| Output not one JSON object | Call denied | Recorded, ignored |
| No output at all | Call denied (no decision) | Treated as `{}` |
| `url` hook: unreachable, timed out or a non-2xx status | Call denied | Recorded, ignored |
| `decision` missing or not `allow`/`deny` (for example `approve`) | Call denied | n/a |
| Sandbox unavailable (no bubblewrap, macOS, Windows) | Call denied | Recorded, ignored |

## Confinement

Hooks run in the Linux process sandbox described in [SANDBOX.md](SANDBOX.md):
bubblewrap namespaces, the seccomp filter, no capabilities, a cleared
environment, a private `/tmp`, output capped at 64 KiB per stream, files at
16 MiB. They differ from `run_command` in three ways:

- the agent's workspace is mounted **read-only** at `/workspace`;
- there is **no network**; per-hook network access is not implemented;
- the timeout is the hook's own `timeout_ms`.

A `url` hook runs no program: the kernel sends the request itself, with the
hook's timeout, and reads at most 64 KiB of reply. Workspace hooks cannot
name a `url`.

This backend is used whatever isolation level the agent itself has. On a host
without it (macOS, Windows, Linux without usable bubblewrap) no hook can run,
so every call a `pre_tool_use` command hook matches is denied. Use `url`
hooks there; `starlings hooks doctor` says which hooks cannot run.

## Records

Every run is written to the agent's activity log (`hook_run`, or `hook_deny`
when a `pre_tool_use` hook denied or failed) with the hook name, and listed in
the signed run receipt: tool-level runs under the call's `hooks`, turn-level
runs (`session_start`, `turn_end`) in the receipt's `hooks`. Each entry has
`hook`, `event`, `source` (`operator` or `workspace`), `outcome` (`allow`,
`deny`, `ok`, `note`, `error`), `detail` and `duration_ms`. The tool-call
stream event's receipt (`ToolCallReceipt::hooks`) carries the same runs.

## Tests

- `crates/kernel/src/hooks.rs` unit tests: matcher, deny, fail-closed on
  malformed, failed, timed-out and widening replies, bounded notes, workspace
  hooks off by default.
- `crates/kernel/src/hooks.rs` also covers the event table, background and
  waiting observers, refusing events, and `url` hooks against a local server.
- `crates/cli/tests/hooks_commands.rs`: `starlings hooks list`, `events`,
  `test` and `doctor`.
- `tests/src/hooks.rs` also drives a turn with the scripted provider and
  checks the model-call, provider-request, prompt, tool and lifecycle events
  and their payloads.
- `tests/src/hooks.rs`: through the live executor and gate: a denied call is
  never executed and never prompts; allow does not skip approval; earlier
  stages run first; receipts and the audit log list hook runs; real hook
  programs in bubblewrap (skipped where it cannot run).
