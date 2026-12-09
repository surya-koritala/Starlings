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
starlings acp --check        # is it ready for an editor? (exit 0 when it is)
starlings acp --setup        # add it to the editors' agent lists
starlings acp --setup-browser # find or install Chromium, turn on the browser tools
```

Logs go to stderr; stdout carries only protocol messages.

## Mapping

| ACP | Starlings |
|---|---|
| `initialize` | Required first. Answers protocol version 1, `loadSession: true`, `promptCapabilities.image`, `sessionCapabilities` (`list`, `resume`, `fork`), `agentInfo` and the [authentication methods](#authentication). |
| `authenticate` | Checks that a model provider is usable, reading the configuration again. |
| `session/new` | `thread_start`: a session is a thread, and the session id is the thread id. The result carries the [modes, models and options](#modes-and-models). |
| `session/load` | Attaches to a stored thread and replays its conversation as `session/update` notifications. |
| `session/list` | The stored sessions that have messages, newest first: `sessionId`, `cwd`, `title` (the first message) and `updatedAt`. `cwd` in the request keeps only that directory's. |
| `session/resume` | Attaches to a stored thread without a replay. |
| `session/fork` | A new session (`thread_fork`) that starts with a copy of the conversation; the original is unchanged. |
| `session/set_mode`, `session/set_model`, `session/set_config_option` | Switch the session's [mode or model](#modes-and-models). |
| `session/prompt` | One turn. Text, resource-link, embedded-resource and [image](#images) blocks become the turn input. Ends with a stop reason. |
| `session/cancel` | `turn_interrupt`; the prompt ends with stop reason `cancelled`. |
| `session/update` | Agent message chunks, tool calls and tool call updates, and the orchestrator's plan. Each sub-agent of an orchestrated run is a tool call of kind `think` ("explorer sub-agent on step s1") that ends `completed` or `failed` with its summary. |
| `session/request_permission` | A `tool_approval` or `plan_approval` server request, or a [question](#questions) for a client without forms. |
| `elicitation/create` | A `user_question` server request, for a client that declared `elicitation.form`. |

The agent runs on the same conversation hub as the CLI and the server, so
every tool call goes through the syscall gate, and a turn writes the same
receipts.

## Authentication

`initialize` offers two methods:

| Method id | Kind | Does |
|---|---|---|
| `configured-provider` | agent | Offered when the configured provider is usable. Nothing to enter. |
| `starlings-setup` | terminal | The client runs the agent's command with `setup` in a terminal: `starlings setup` picks a provider, takes its key and a model. The same command is under `_meta."terminal-auth"`. |

With no usable provider `starlings acp` still starts; `session/new` answers
error `-32000` (authentication required) until `authenticate` finds one.
`authenticate` reads the configuration file again, so a key entered in the
terminal method is used without restarting the agent.

## Modes and models

Every session the client opens (`session/new`, `session/load`,
`session/resume`, `session/fork`) answers with `modes`, `models` (when the
model is known) and `configOptions` (the same two as select options, ids
`mode` and `model`).

| Mode | Prompts |
|---|---|
| `direct` | go straight to the agent. The default. |
| `auto` | triage decides between a direct answer and a plan. The default with `--orchestrate` or `[orchestrator] enabled`. |
| `orchestrate` | research, report a plan and wait for approval before any change. |
| `dry-run` | changing tool calls are judged, not executed (the same as `/dry-run on`). |

`session/set_mode` (or `session/set_config_option` with `configId: "mode"`)
switches it and is followed by `current_mode_update` and
`config_option_update`.

`session/set_model` (or `configId: "model"`) takes `MODEL` or
`PROVIDER:MODEL` and switches this session only, as `/model` does in the
chat; `/model MODEL --save` as a prompt also writes it to the configuration
file. The model list is what the provider reports, asked once per
connection with a three-second limit.

## Images

Image blocks (PNG, JPEG, WebP or GIF, base64) and embedded resources that
carry an image go to the model with the prompt, under the same limits as
every other surface. An image whose bytes are not its declared type refuses
the prompt (`-32602`). Images apply to direct turns: in `auto` mode a prompt
with images runs direct, and in `orchestrate` mode the images are left out
and the prompt says so. Audio blocks are dropped and named in the prompt.

## Questions

When the agent asks the user something (`ask_user`), a client that declared
`clientCapabilities.elicitation.form` gets `elicitation/create` with a form
of one `answer` field (an `enum` of the suggested answers when there are
any); `accept` answers, `decline` and `cancel` leave the question
unanswered. Any other client gets `session/request_permission` with tool
call id `question-<id>`, one `allow_once` option per suggested answer
(`choice-0`, `choice-1`, ...) and `skip`.

## Configuration

```toml
[acp]
default_mode = "direct"  # direct | auto | orchestrate | dry-run
images = true            # accept image blocks
questions = true         # show the agent's questions; false: the turn goes on unanswered
list_models = true       # ask the provider for its models
chat_commands = true     # offer the chat's slash commands
```

All five are optional; the values shown are the defaults (`default_mode`
defaults to `auto` when the agent is started orchestrated).

## Editor setup

`starlings acp --setup [zed|jetbrains|vscode|all] [--print] [--orchestrate]`
adds one `Starlings` entry to the editor's agent list and leaves everything
else in the file as it is:

| Editor | File | Entry |
|---|---|---|
| Zed | `~/.config/zed/settings.json` (`%APPDATA%\Zed\settings.json` on Windows) | `agent_servers.Starlings = {type: "custom", command, args: ["acp"], env: {}}` |
| JetBrains IDEs | `~/.jetbrains/acp.json` | `agent_servers.Starlings = {command, args: ["acp"], env: {}}` |
| VS Code | none | VS Code has no agent list of its own; the command is printed for the ACP client extension in use. |

`command` is the path of the running `starlings`. A settings file that is
not plain JSON (comments, trailing commas) is not rewritten: the entry is
printed to paste. `--print` writes nothing. The entries are checked by unit
tests against temporary directories, not against the editors.

### Browser

`starlings acp --setup-browser [--yes] [--no-install] [--no-policy] [--executable PATH]`
gets the browser tools ready for editor sessions:

1. It finds Chrome, Chromium or Edge (`--executable`, `[browser] executable`,
   `STARLINGS_BROWSER_EXECUTABLE`, then `PATH` and the usual install folders).
2. With none found it offers the system's install command (`brew install
   --cask chromium`, `apt-get`, `dnf`, `pacman`, `zypper` or `winget`) and
   runs it after you say yes, or straight away with `--yes`. `--no-install`
   only looks.
3. It writes `[browser] enabled = true` and `executable` to the
   configuration and, unless `--no-policy` or a `policy_file` is set, a
   `mac_rules` entry letting the `standard` and `elevated` profiles use the
   `browser` action. The built-in rules are written out with it, since a
   `mac_rules` list in the file replaces them.

The browser tools also need a build with the `browser` feature
(docs/COMPUTER_CONTROL.md); the command says so when this one has none.

The `vscode-extension/` folder in the repository is a separate, older
integration that runs `starlings -c`; it does not speak ACP.

## Slash commands

After a session is opened the agent sends an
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

The chat's own commands follow in the same update and run on the chat's
code: `/help`, `/model`, `/retry`, `/compress` (`/compact`), `/continue`,
`/memory`, `/mcp`, `/cost` (`/usage`), `/status`, `/id`, `/desktop` and any
command added to the chat later. `/retry` takes the last exchange back and
asks it again as the prompt's turn. The commands that open, switch or close
a conversation (`/clear`, `/new`, `/resume`, `/quit`) and `/peripheral` are
not offered: the editor manages sessions, and devices are granted at a
terminal. `[acp] chat_commands = false` leaves only the table above.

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

- A question without suggested answers can only be skipped by a client
  without forms.
- `session/list` is not paged: it returns at most the 50 newest sessions.
- MCP servers the client offers in `session/new` are not connected; the
  agent uses the servers in its own configuration (`starlings mcp`).
- No steering while a prompt runs.
- No file-system or terminal client capabilities are used: tools run in the
  Starlings sandbox, not through the client.
- Audio content blocks are dropped; the prompt records that one was attached
  and omitted.
- The additions above (sessions, modes, models, images, questions,
  authentication, the chat commands) are covered by the in-process tests
  only; they have not been run against acpx or an editor.
- See [PARITY.md](PARITY.md) for the full comparison with other surfaces.
