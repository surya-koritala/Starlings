# HTTP API server

`starlings serve` exposes the agent over HTTP in two forms:

- the OpenAI shapes (`/v1/chat/completions`, `/v1/responses`, `/v1/models`), so
  a stock OpenAI client library, a chat front end or any tool that takes a
  "base URL and API key" can talk to Starlings;
- a REST API for sessions (`/api/sessions`) and scheduled jobs (`/api/jobs`).

A request is a real agent turn on the conversation hub: the model works with
the agent's tools, and every tool call goes through the syscall gate, the
budgets and the signed receipt, exactly as a turn typed into the terminal does.

Maturity is recorded in [capabilities.toml](capabilities.toml).

## Start

```bash
starlings serve                      # http://127.0.0.1:7790/v1
starlings serve --bind 127.0.0.1:9000 --no-jobs
starlings serve key                  # print the API key
```

The first start generates a key, prints it once and keeps it in
`<data_dir>/api_server/key` (mode 0600). Set your own with the environment
variable `STARLINGS_API_KEY` (or the variable `key_env` names), or with `key`
in the configuration file.

The same server also runs inside `starlings gateway` when
`[api_server] enabled = true`, and inside `starlings-server` with
`STARLINGS_SERVER_API=1` (or `=ADDR`).

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:7790/v1", api_key="<the key>")
answer = client.chat.completions.create(
    model="starlings",
    messages=[{"role": "user", "content": "What changed in this repository today?"}],
)
print(answer.choices[0].message.content)
```

## Authentication and network

Every route except `GET /health` and `GET /v1/health` needs
`Authorization: Bearer KEY` (`x-api-key: KEY` is accepted too). A missing or
wrong key is answered `401` with the OpenAI error object.

The server listens on loopback. It has no TLS of its own: to reach it from
another machine, put a TLS proxy in front and set `allow_remote = true`.
Browser pages may call it only from the origins in `cors_origins`.

## Configuration

Every behaviour is a key of `[api_server]` in the configuration file:

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Also serve the API from `starlings gateway` and `starlings-server` |
| `bind` | `"127.0.0.1:7790"` | Address to listen on (`--bind`) |
| `key_env` | `"STARLINGS_API_KEY"` | Environment variable that holds the key |
| `key` | unset | The key itself; prefer `key_env` |
| `allow_remote` | `false` | Accept an address that is not loopback (`--allow-remote`) |
| `cors_origins` | `[]` | Browser origins allowed to call the API; `"*"` for any |
| `model_name` | `"starlings"` | Model name the API answers to besides the configured model (`--model-name`) |
| `honor_model` | `false` | Switch models when a request names another model of the provider, or `provider:model`. The switch applies to every conversation on that provider |
| `list_provider_models` | `true` | List the provider's models in `/v1/models` |
| `session_reuse` | `true` | Continue the conversation a chat-completions request repeats the history of |
| `tool_progress` | `"comment"` | How a stream reports tool calls: `none`, `comment` (lines every client ignores) or `event` (`starlings.tool` events) |
| `heartbeat_seconds` | `15` | Seconds between keep-alive comments of a stream; `0` for none |
| `max_body_bytes` | `67108864` | Largest request body; `0` for no limit |
| `max_stored_responses` | `0` | Stored responses kept; `0` keeps all |
| `interrupt_on_disconnect` | `true` | Stop a streamed turn when its client goes away |
| `permission_profile` | the configuration's | Permission profile of conversations the API starts |
| `mode` | `"direct"` | How `/v1` turns run: `direct`, `auto` or `orchestrate` |
| `workspace` | the start directory | Working directory of conversations the API starts |
| `jobs` | `true` | Run scheduled jobs in `starlings serve` (`--no-jobs`) |

## OpenAI-compatible routes

| Route | What it does |
|---|---|
| `GET /v1/models`, `GET /v1/models/{id}` | `model_name`, the configured model and the provider's models |
| `POST /v1/chat/completions` | One turn; `stream: true` gives `chat.completion.chunk` events and `[DONE]`; `stream_options.include_usage` adds the usage chunk |
| `POST /v1/responses` | One turn as a response object; `stream: true` gives the typed `response.*` events |
| `GET /v1/responses/{id}`, `DELETE /v1/responses/{id}` | A stored response |

What a request can carry:

- `messages` (chat) or `input` and `instructions` (responses). System and
  developer messages are added to the agent's system prompt. Text parts and
  images as data URLs (`data:image/png;base64,...`) are accepted.
- `model`: any name is accepted and echoed. It changes the model only with
  `honor_model = true`.
- `tools`: not offered to the model. The agent uses its own tools; the tool
  calls it made are listed in the answer's `starlings.tool_calls`. Messages
  with role `tool` are ignored.
- Sampling parameters (`temperature`, `max_tokens`, ...) are accepted and not
  applied: the model settings are the configuration's.

Which conversation a request belongs to:

- `X-Starlings-Session-Id: <id>` continues that session with the last user
  message. Every answer carries this header.
- Without it, a chat-completions request that repeats the history of a
  conversation this server answered continues that conversation
  (`session_reuse`). A request with a history the server has not seen starts a
  session from that history.
- `/v1/responses` with `previous_response_id` continues the conversation of
  that response. Naming a response that is not the newest of its conversation
  starts a branch from the conversation as it was at that response.
  `store: false` answers without keeping the response.

Answers carry one extra object, `starlings`: `session_id`, `stop_reason`,
`receipt_id`, `tool_calls` and `llm_requests`.

A turn through `/v1` is not attached to a person: a tool call that needs
approval is reported to the model as denied, as in any headless run. Use a
session with `interactive: true` (below) to answer approvals over HTTP.

A turn that fails is answered with an error (`500`, or `502` for a provider
failure; an `error` event on a stream), never with an empty answer.

## Sessions

| Route | What it does |
|---|---|
| `GET /api/sessions` (`?limit=`) | Sessions, newest first |
| `POST /api/sessions` | New session; `title`, `instructions` |
| `GET /api/sessions/{id}` | One session, its current turn and pending requests |
| `PATCH /api/sessions/{id}` | Rename (`title`) |
| `DELETE /api/sessions/{id}` | Stop its agent and remove it from the list; the stored conversation and receipts are kept |
| `GET /api/sessions/{id}/messages` (`?limit=&offset=&include_system=true`) | The conversation |
| `GET /api/sessions/{id}/messages/{n}` | One message |
| `POST /api/sessions/{id}/fork` | A new session with a copy of the conversation |
| `POST /api/sessions/{id}/chat` | Run a turn: `input`, optional `images` (`[{media_type, data}]`, base64), `mode`, `interactive` |
| `POST /api/sessions/{id}/chat/stream` | The same as server-sent events: one event per turn item, named after the item (`agent_message_delta`, `tool_call_started`, `server_request`, ...), then `done` |
| `POST /api/sessions/{id}/model` | Switch model: `model` (`MODEL` or `PROVIDER:MODEL`), `save` |
| `POST /api/sessions/{id}/steer` | Add a message to the running turn (`text`) |
| `POST /api/sessions/{id}/interrupt` | Stop the running turn |
| `POST /api/sessions/{id}/requests/{request_id}` | Answer a question or an approval |

With `"interactive": true` a turn pauses for questions, tool approvals and
plan approvals. Each arrives as a `server_request` event; answer it with
`{"decision": "approve"}`, `{"decision": "deny", "reason": "..."}` or
`{"decision": "answer", "text": "..."}`. An approval is for one exact call
and can be given once.

## Jobs

| Route | What it does |
|---|---|
| `GET /api/jobs` | Scheduled jobs |
| `POST /api/jobs` | Add: `schedule`, `prompt`, optional `deliver` |
| `GET /api/jobs/{id}` | One job with its last run |
| `PATCH /api/jobs/{id}` | Change `schedule`, `prompt`, `deliver`, `paused` |
| `DELETE /api/jobs/{id}` | Remove |
| `POST /api/jobs/{id}/pause`, `/resume` | Pause or resume |
| `POST /api/jobs/{id}/run` | Run now |
| `POST /api/cron/fire` | Start every job that is due now |

`run` and `fire` need a process that runs jobs: `starlings serve` and
`starlings gateway` do; `starlings-server` answers `503`.

## Other routes

| Route | What it does |
|---|---|
| `GET /health`, `GET /v1/health` | `{"status": "ok"}`, no key needed |
| `GET /health/detailed` | Version, uptime, provider, model, session and job counts, MCP servers |
| `GET /v1/capabilities` | What this server supports and its routes |
| `GET /v1/skills` | Installed skills |
| `GET /v1/toolsets` | Registered tools grouped by what they do (`read`, `write`, `net`, `exec`, ...) |

## Limits

- One request per connection (`Connection: close`).
- The server keeps its own state (the key, stored responses, which request
  continues which session) in `<data_dir>/api_server/`.
- Tested with a scripted model against request and response fixtures in the
  shapes of the OpenAI client libraries (`crates/cli/tests/api_server.rs`).
