# ACP agent

`starlings acp` runs Starlings as an agent of the Agent Client Protocol:
JSON-RPC 2.0, one message per line, on stdin and stdout. It targets **ACP
protocol version 1**. The schema types are isolated in
`crates/cli/src/acp/schema.rs`, which names that version; nothing else in the
workspace depends on the ACP shapes.

**Checked against one real ACP client, headless.** The agent is tested in
process (`crates/cli/tests/acp.rs`) against the types in this repository, and
end to end against [acpx](https://github.com/openclaw/acpx) 0.23.0, a
published headless ACP client built on the official TypeScript SDK
(`@agentclientprotocol/sdk` 1.9), with a scripted local model (see
[A real client](#a-real-client-acpx)). No editor has been connected to it.
One live-model run over stdio with a scripted JSON-RPC client is recorded in
[LIVE_ACCEPTANCE.md](LIVE_ACCEPTANCE.md).

```bash
starlings acp                # direct turns
starlings acp --orchestrate  # prompts go through the orchestrator
```

Logs go to stderr; stdout carries only protocol messages.

## Mapping

| ACP | Starlings |
|---|---|
| `initialize` | Required first. Answers protocol version 1 and `loadSession: true`. |
| `session/new` | `thread_start`: a session is a thread, and the session id is the thread id. |
| `session/load` | Attaches to a stored thread and replays its conversation as `session/update` notifications. |
| `session/prompt` | One turn. Text and resource-link blocks become the turn input. Ends with a stop reason. |
| `session/cancel` | `turn_interrupt`; the prompt ends with stop reason `cancelled`. |
| `session/update` | Agent message chunks, tool calls and tool call updates, and the orchestrator's plan. Each sub-agent of an orchestrated run is a tool call of kind `think` ("explorer sub-agent on step s1") that ends `completed` or `failed` with its summary. |
| `session/request_permission` | A `tool_approval` or `plan_approval` server request. |

The agent runs on the same conversation hub as the CLI and the server, so
every tool call goes through the syscall gate, and a turn writes the same
receipts.

## Slash commands

After `session/new` and `session/load` the agent sends an
`available_commands_update` with these commands. A prompt that is one of them
is served by the conversation hub as the operator and answered with an agent
message; it never reaches the model.

| Command | Does |
|---|---|
| `/checkpoints` | Lists the session's file checkpoints. |
| `/rewind [ID] [--files\|--conversation\|--both] [--force]` | Restores files and/or forks the conversation to before checkpoint `ID` (default: the start of the latest turn). |
| `/undo [--force]` | Undoes the last changing step. |
| `/dry-run [on\|off]` | Following prompts run in dry-run mode: changing tool calls are judged, not executed. |
| `/skills` | Lists the skills that apply to the session. |
| `/receipt [RECEIPT_ID]` | Shows the verified receipt of the latest turn (or of one of the session's runs) in readable form, followed by the receipts of the sub-agents and verifiers it spawned. |
| `/skill enable\|disable NAME [SCOPE]` | Switches one of them. |

Any other prompt that starts with `/` goes to the agent unchanged.

## Permissions

A call that needs approval is sent as `session/request_permission` with
allow once and reject once. When the server offers a session approval rule
for the call (see
[Session approval rules](PROTOCOL.md#session-approval-rules)), a third
option, "Allow for this session" (`allow_session`, kind `allow_always`),
approves the call and installs the rule the server suggests: later calls it
covers in this session run without asking. Calls no rule may approve
(deletes and sub-agents' calls among them) get only the two single-use
options. Only an explicit allow approves the call; a rejection, a cancelled
outcome, an unknown option or an error denies it.

An orchestrator plan is sent the same way, with tool call id `plan-v<N>`.
Allow approves the plan and reject rejects it. ACP has no way to ask for
changes to a plan; reject and prompt again.

## A real client: acpx

`scripts/acp_client_check.py` runs one task through acpx twice: "look at the
workspace, then delete victim.txt", with `permission_profile = "elevated"`
so that `delete_file` needs approval.

```bash
cargo build -p starlings-cli --bin starlings
python3 scripts/acp_client_check.py --starlings target/debug/starlings --out /tmp/acp-check
```

It needs Python 3 and Node.js 22.13 or newer with npm; it installs
`acpx@0.23.0` into the output directory (or takes `--acpx <command>`). The
model is an OpenAI-compatible server in the script that answers with
`list_directory`, then `delete_file`, then a text that quotes the last tool
result. No paid API is called and no network is used besides the npm
install.

acpx starts `starlings acp` itself (`acpx --agent '<command>' --cwd
<workspace> exec <prompt>`). A transparent stdio relay between the two writes
every JSON-RPC line to `wire.jsonl`, and the script checks from that
transcript:

| Run | acpx flag | Checked |
|---|---|---|
| allow | `--approve-all` | one `session/request_permission` for the `delete` call; acpx answers `optionId: "allow"`; `victim.txt` is gone, `keep.txt` is not; the prompt ends `end_turn`; acpx prints the final answer and exits 0. |
| deny | `--deny-all` | the same request; acpx answers `optionId: "reject"`; `victim.txt` is still there; the model is told the call was denied; the prompt ends `end_turn`; acpx exits 5, its code for "every permission request was denied". |

Both runs also require that no JSON-RPC error crosses the wire. acpx
validates the agent's messages with the SDK's schema, so the `initialize`
result, `session/update` notifications (`tool_call`, `tool_call_update`,
`agent_message_chunk`, `available_commands_update`) and the permission
request were accepted as sent: no field had to change on first contact.

Not covered by this check: `session/load`, `session/cancel`, slash commands
and the orchestrated plan approval (`--orchestrate`), which the in-process
tests cover; and the client capabilities acpx offers (`fs`, `terminal`),
which the agent does not use.

## Limits

- No user questions: ACP version 1 has no free-text question to the user, so
  the agent declares it cannot ask and `ask_user` proceeds unanswered.
- No steering while a prompt runs.
- No authentication methods, no file-system or terminal client capabilities
  are used: tools run in the Starlings sandbox, not through the client.
- Image and audio content blocks are dropped; the prompt records that one was
  attached and omitted.
- See [PARITY.md](PARITY.md) for the full comparison with other surfaces.
