# MCP servers as tools

> In open security mode (the default of the CLI, desktop app, gateway and
> jobs) stdio servers run as ordinary programs and HTTP servers are reached
> directly; the sandbox and egress allow-lists below apply in guarded mode.
> See [SECURITY_MODES.md](SECURITY_MODES.md).

Starlings can use tools, resources and prompts from Model Context Protocol
(MCP) servers. Each server is declared in the configuration file; its tools
appear to agents as `mcp__<server>__<tool>` and every call goes through the
syscall gate like any other tool. (Starlings is also an MCP *server*,
`kernel::mcp_server`; that is described in [PROTOCOL.md](PROTOCOL.md) and is
unrelated to this page.)

Linux analogue: FUSE. A user-space server supplies entries that the kernel
mounts into its namespace; the server runs with its own, smaller authority,
and each access is still checked by the kernel.

## Quick start

```sh
# A local server (stdio). It runs in the native process sandbox.
starlings mcp add notes -- /opt/mcp-notes/bin/notes-server --quiet

# A remote server (Streamable HTTP) that signs in with OAuth.
starlings mcp add linear --oauth https://mcp.linear.app/mcp

# A well-known server from the preset list (`starlings mcp presets`).
starlings mcp add --preset github

# Servers from the `mcpServers` JSON block other MCP clients use.
starlings mcp import ~/path/to/mcp.json

starlings mcp list
starlings mcp test notes
```

`add` writes a `[[mcp.servers]]` entry (comments and the rest of the file are
kept), then starts the server once in its sandbox and prints what it offers
and how long each step took. A server that does not start is saved with
`enabled = false` and the reason is printed; fix it, then
`starlings mcp test NAME` and `starlings mcp enable NAME`.

| Command | What it does |
|---|---|
| `mcp add NAME [OPTIONS] -- COMMAND [ARG...]` | Add a stdio server |
| `mcp add NAME [OPTIONS] URL` | Add a Streamable HTTP server; its host goes on its allow-list (`--sse`: the older HTTP+SSE transport) |
| `mcp add --preset PRESET [NAME] [-- ARG...]`, `mcp presets` | Add a well-known server from the preset list; list the presets |
| `mcp add-json NAME JSON` | Add one entry of an `mcpServers` block |
| `mcp import FILE\|- [--yes]` | Add every entry of an `mcpServers` (or `servers`) block, after showing what each may reach and asking |
| `mcp list`, `mcp get NAME` | Entries, network, sign-in state, cached tool count |
| `mcp test NAME` | Start the server, list its tools, time start, `tools/list` and `ping` |
| `mcp remove NAME` | Remove the entry and its stored credentials (its directory is kept) |
| `mcp enable NAME`, `mcp disable NAME` | Offer, or stop offering, its tools |
| `mcp configure NAME [--enable TOOL] [--disable TOOL] [--only TOOL,...] [--all]` | Choose which of the server's tools are offered; with no option, pick on the terminal (or print the list when there is none) |
| `mcp scan [NAME] [--pin] [--fail-on SEVERITY]` | Security scan of the entries and their remembered tool lists |
| `mcp login NAME [--no-browser\|--paste\|--device]`, `mcp logout NAME` | OAuth sign-in to an HTTP server |
| `mcp resources NAME`, `mcp read NAME URI` | List and read its resources |
| `mcp prompts NAME`, `mcp prompt NAME PROMPT [KEY=VALUE...]` | List and render its prompts |

Options of `add`: `--env NAME[=VALUE]`, `--allow-host HOST`, `--allow-port
PORT`, `--readonly-path PATH`, `--memory-mb N`, `--bearer-token-env
NAME[=VALUE]`, `--oauth`, `--client-id ID`, `--client-secret-env NAME`,
`--scope SCOPE`, `--callback-port PORT`, `--approval none|user|administrator`,
`--trust-read-only-hints`, `--group GROUP`, `--sse`, `--tool TOOL`,
`--exclude-tool TOOL`, `--no-sampling`, `--sampling-provider NAME`,
`--sampling-max-tokens N`, `--no-elicitation`, `--disabled`, `--replace`,
`--no-test`. Every command takes `--config FILE` and, where it prints data,
`--json`.

In a session, `/mcp` shows each server's state, `/mcp tools NAME` its
offered and hidden tools, `/mcp enable NAME` and `/mcp disable NAME` change
the entry and apply it, `/mcp restart [NAME]` stops and starts servers, and
`/mcp reload` (also `/reload mcp`) applies the configuration file now.

## Configuration

```toml
[mcp]
max_restarts = 3          # restarts after a crash before the server stays down
call_timeout_secs = 600   # one tools/call
lazy = true               # start servers with a cached tool list at their first call
auto_reload = true        # apply changes to [mcp] in this file while running
legacy_sse_fallback = true # try HTTP+SSE when an http server refuses Streamable HTTP
# sampling_provider = "anthropic"  # provider for sampling requests (default: the default provider)

# Deliver server notifications to a webhook (see "Events").
# [mcp.events]
# webhook_url = "https://hooks.example.com/mcp"
# secret_env = "MCP_EVENTS_SECRET"          # signs each delivery
# events = ["tools/list_changed", "resources/updated"]   # default: all but progress and cancelled

# A local server over stdio, started in the native process sandbox.
[[mcp.servers]]
name = "notes"                              # [a-z0-9_-], no "__", at most 32
command = "/opt/mcp-notes/bin/notes-server" # absolute path, or a name on the sandbox PATH
args = ["--quiet"]
env = ["NOTES_LOG_LEVEL"]                   # names; values come from the environment or the credential store
readonly_paths = ["/opt/mcp-notes"]         # extra host paths, read-only, same path
memory_mb = 1024
allowed_hosts = []                          # empty: no network at all
approval = "user"                           # for every non-read-only tool (default)
trust_read_only_hints = false               # default
# group = "research"                        # only agents in this namespace group see the tools
# enabled = false                           # keep the entry, offer nothing
# tools = ["search", "read"]                # offer only these tools (default: all)
# exclude_tools = ["delete_note"]           # hide these tools
# sampling = false                          # do not let the server ask the model (default true)
# sampling_provider = "local"               # provider for its sampling requests
# sampling_max_tokens = 2000                # output limit of one sampling request
# elicitation = false                       # do not let the server ask the user (default true)
# subscribe = ["note://inbox"]              # resources whose updates the server should announce

# A remote server over Streamable HTTP with a bearer token.
[[mcp.servers]]
name = "docs"
transport = "http"
url = "https://mcp.example.com/mcp"
bearer_token_env = "DOCS_MCP_TOKEN"          # the token is read from this variable (or the credential store)
allowed_hosts = ["mcp.example.com"]
# event_stream = false                       # do not keep a stream open for notifications between calls

# A remote server that speaks only the older HTTP+SSE transport.
[[mcp.servers]]
name = "old"
transport = "sse"
url = "https://old.example.com/sse"
allowed_hosts = ["old.example.com"]

# A remote server that signs in with OAuth (`starlings mcp login linear`).
[[mcp.servers]]
name = "linear"
transport = "http"
url = "https://mcp.linear.app/mcp"
allowed_hosts = ["mcp.linear.app"]
[mcp.servers.oauth]
# client_id = "..."            # a client registered by hand; default: registered at sign-in
# client_secret_env = "..."    # its secret, for a confidential client
# scopes = ["read"]            # default: what the server advertises
# callback_port = 33418        # fixed loopback port for a pre-registered redirect URI
```

`starlings` and `starlings-server` register the servers after the kernel is
up (`AgentKernelImpl::connect_mcp_servers`). A server that cannot start is
reported on standard error and its tools are absent; nothing else fails.
Embedders call `configure_mcp` (done by `from_config`) and then
`connect_mcp_servers` themselves.

`network` in other harnesses corresponds to `allowed_hosts` here: an empty
list is `network = "none"`, a list is the egress allow-list for that server.
`[sandbox] denied_network_hosts` applies to every MCP server as well and wins
over `allowed_hosts`.

### Importing an `mcpServers` block

`starlings mcp import FILE` (or `-` for standard input) and `add-json` read
the JSON block many MCP clients share: `{"mcpServers": {NAME: {...}}}`, or
`{"servers": {...}}`. Each entry is mapped:

| JSON | Starlings |
|---|---|
| `command`, `args` | `command`, `args` (stdio) |
| `env: {"KEY": "value"}` | `env = ["KEY"]`; the value goes to the credential store |
| `env: {"KEY": "${KEY}"}` | `env = ["KEY"]`, read from the environment |
| `url` (`type` `http`, `streamable-http` or absent) | `transport = "http"`, `url`, the URL's host (and a non-default port) on `allowed_hosts` |
| `headers: {"Authorization": "Bearer T"}` | `bearer_token_env = "MCP_<NAME>_TOKEN"`; the token goes to the credential store (`Bearer ${VAR}` becomes `bearer_token_env = "VAR"`) |
| `disabled: true` | `enabled = false` |
| `url` with `type: "sse"` | `transport = "sse"` (the older HTTP+SSE transport) |
| `cwd`, other headers | not carried over; a note says so |

Names are made valid (`"Local Files"` becomes `local-files`). An existing
entry of the same name is kept unless `--replace` is given. The file
decides which hosts a server reaches and which variables it receives, so
`import` first lists, per server, its command or URL, network hosts,
environment names, bearer variable and the values it would store, and saves
nothing until the operator answers yes (or passes `--yes`). A reference to
another variable (`"KEY": "${OTHER}"`) is never resolved by the import.
Each imported server is then started once, as with `add`, unless
`--no-test` is given.

## Credentials

Secrets are never written to the configuration file, the database, receipts,
tool results or status reports.

- `env` names and `bearer_token_env` are read from the kernel's environment
  first, then from the credential store (`--env NAME=VALUE`,
  `--bearer-token-env NAME=VALUE` and imports put values there).
- OAuth tokens (with the token endpoint and client they belong to) are kept
  in the credential store after `starlings mcp login`.
- The credential store is the macOS Keychain or the Windows Credential
  Manager (service `dev.starlings.mcp`), with owner-only (0600) files under
  `<data_dir>/mcp/.secrets/` as the fallback for a value the system store
  cannot take; on Linux, and with `STARLINGS_MCP_CREDENTIALS=file`, the files
  alone. Embedders install a store with `McpManager::set_secret_store`.
- `starlings mcp remove` deletes the server's stored values; `logout` deletes
  its sign-in.

### OAuth

`starlings mcp login NAME` (also run by `add --oauth` on a terminal):

1. sends one unauthenticated request; a 401 may name the server's protected
   resource metadata (RFC 9728), otherwise
   `/.well-known/oauth-protected-resource` is tried;
2. reads the authorization server's metadata (RFC 8414, then OpenID
   discovery; for servers without protected resource metadata, the server's
   own origin with `/authorize`, `/token` and `/register`), checks the issuer
   and that PKCE with S256 is offered;
3. registers a public client (RFC 7591) unless `oauth.client_id` is set;
4. listens on `http://127.0.0.1:<port>/callback`, prints the authorization
   URL and opens the browser (`--no-browser` only prints it; `--paste` reads
   the redirect address from the terminal instead, see below);
5. waits up to five minutes for the redirect, ignores any request whose
   `state` does not match, and exchanges the code with the PKCE verifier and
   the server URL as the resource indicator (RFC 8707).

Every URL of a sign-in comes from the server's answers, so every request
(the probe, the metadata documents, registration, the token endpoint) and
the authorization page itself must pass the server's own egress policy:
`https` only (plain `http` only to a loopback IP literal the server lists),
a host and port on `allowed_hosts`/`allowed_ports`, never a host on the
deny list, and public addresses only unless an IP literal is listed; the
admitted addresses are pinned and redirects and ambient proxies are off. An
authorization server on another host (`auth.example.com` for
`mcp.example.com`) is therefore contacted only once it is on the server's
`allowed_hosts`: `starlings mcp login` names the host and, on a terminal,
offers to add it.

Two more ways to sign in, for a machine without a browser:

- `starlings mcp login NAME --paste` prints the authorization URL. Open it
  in a browser anywhere; after you approve, the browser is sent to
  `http://127.0.0.1:<port>/callback?code=...`, which cannot load on another
  machine. Paste that whole address (or the code alone) into the terminal.
  An address whose `state` belongs to another sign-in is refused, and the
  code is still bound to this sign-in by PKCE.
- `starlings mcp login NAME --device` uses the device flow (RFC 8628) when
  the authorization server has a `device_authorization_endpoint`: it prints
  a page and a short code to enter on any device, then asks the token
  endpoint at the server's interval (slowing down when told to) until you
  approve, refuse, or the code expires. The client is registered for the
  device grant unless `oauth.client_id` is set.

Both go through the same egress policy as the browser flow.

When the kernel connects, the access token is sent as a bearer token. It is
refreshed a minute before it expires and once more when the server answers
401 (the request is then sent again: the server refused it before acting on
it), through the same egress policy. A refresh that fails, or a sign-in that
is missing, is reported with the command to run: `starlings mcp login
NAME`.

## Isolation

- **stdio servers run only in the native process sandbox**, whatever
  `[sandbox] isolation` is set to (see [SANDBOX.md](SANDBOX.md)):
  - **Linux**: bubblewrap namespaces, the seccomp filter, no capabilities,
    `--die-with-parent`. The server sees the read-only system directories,
    its executable (when `command` is an absolute path, only that file is
    bound), `readonly_paths`, and a private state directory at `/workspace`.
  - **macOS**: a Seatbelt profile applied and policed by
    `starlings-sandbox-supervisor`, as for commands: the server reads the
    system directories, its executable and `readonly_paths`, and writes only
    its state directory and a private temporary directory. When the kernel
    closes the server (or exits), the supervisor stops it and every process
    it started.
  - **Windows**: an AppContainer of its own without capabilities, granted
    its state directory, its executable and `readonly_paths` (the grants are
    revoked when it stops), and a job that kills every process in it when
    the server stops or the kernel exits.

  The state directory is `<data_dir>/mcp/<server>` (mode 0700, kept across
  restarts). The server does not see agent workspaces, the Starlings
  database, the credential store or the user's home.
- `readonly_paths` (and `[sandbox] readonly_paths`) must be existing
  absolute paths that neither contain nor lie inside the Starlings data
  directory or `<data_dir>/mcp`, so no server can read the database, the
  credential files or another server's directory.
- Its environment is the sandbox's (`PATH`, `HOME`, `TMPDIR`, `LANG`) plus
  the variables named in `env`. `PATH`, `HOME`, `TMPDIR`, proxy variables,
  `LD_*` and `DYLD_*` cannot be passed.
- Network: none unless `allowed_hosts` is set. Then the server's traffic
  goes through a per-server egress proxy (the same one `run_command` uses:
  deny list first, then the allow list, ports 80/443 unless
  `allowed_ports` is set, public addresses only unless an IP literal is
  listed), named by `HTTP(S)_PROXY`. On Linux the server has its own network
  namespace and reaches the proxy through `starlings-sandbox-forwarder`
  (without it the server is not started); on macOS the profile allows one
  connection target, the proxy's loopback port. On Windows a server that
  lists `allowed_hosts` is not started: an AppContainer cannot limit egress
  to an allow-list.
- **Fail closed.** Where the sandbox is missing or fails its self-test, a
  stdio server is not started and the reason is reported. There is no
  unconfined fallback and no option to run an MCP server as a plain host
  process. The container backend is not used for MCP servers.
- **HTTP servers** (Streamable HTTP and HTTP+SSE) are contacted only when the URL's host and port pass the
  server's egress policy. The resolved addresses must be public (unless an
  IP literal is listed) and are pinned for the connection; redirects and
  ambient proxies are disabled. `https` is required except for a loopback IP
  literal.

## Declarations

Server metadata is untrusted, so the kernel derives each tool's security
declaration itself:

| Server | Tool | Operation | Action | Capabilities | Approval |
|---|---|---|---|---|---|
| stdio | default | `call` | `exec` | `CAP_EXEC` (+ `CAP_NET_ACCESS` with `allowed_hosts`) | `approval` (default `user`) |
| stdio | `readOnlyHint: true` and `trust_read_only_hints = true` | `call_read_only` | `read` | none (+ `CAP_NET_ACCESS` with `allowed_hosts`) | none |
| stdio | `list_resources`, `read_resource`, `list_prompts`, `get_prompt` | `protocol_call` | `exec` | `CAP_EXEC` (+ `CAP_NET_ACCESS` with `allowed_hosts`) | `approval` (default `user`) |
| stdio | the same, with `trust_read_only_hints = true` | `resources_list`, `resource_read`, `prompts_list`, `prompt_get` | `read` | none (+ `CAP_NET_ACCESS` with `allowed_hosts`) | none |
| http | default | `remote_call` | `net` | `CAP_NET_ACCESS` | `approval` (default `user`) |
| http | `readOnlyHint: true` and `trust_read_only_hints = true` | `remote_read_only` | `net` | `CAP_NET_ACCESS` | none |
| http | `list_resources`, `read_resource`, `list_prompts`, `get_prompt` | `remote_protocol_call` | `net` | `CAP_NET_ACCESS` | `approval` (default `user`) |
| http | the same, with `trust_read_only_hints = true` | `remote_resources_list`, ... | `net` | `CAP_NET_ACCESS` | none |

The MAC resource of every MCP tool is `mcp:<server>/<tool>`, so MAC rules
can name a server or a tool. `syscall_gate::classify_tool` labels any
`mcp__` name `exec`. Only read-only tools are allowed in research mode and
dry runs; the `read-only` permission profile may call trusted read-only
tools and the trusted resource and prompt reads of stdio servers. Tools whose names
are not `[A-Za-z0-9_-]`, whose full name would exceed 64 bytes, or whose
input schema is not an object (or is over 16 KiB) are not offered; they are
listed under `skipped` in the server's status, as is a server tool whose
name is taken by one of the four protocol tools.
With `group` set, the tools are tagged with that group's tool namespace and
agents outside it get `NotInNamespace`.

Every result is
`{"server", "trust": "untrusted_mcp_content", ...}`: a tool call adds `tool`,
`is_error`, `content` and `structured_content`; `read_resource` adds `uri`
and `content`; `list_resources` adds `resources` and `templates`;
`list_prompts` adds `prompts`; `get_prompt` adds `name`, `description` and
`messages` (`{role, text}`). The `trust` label taints the turn for memory
writes, as web content does. Text content is kept (truncated at 64 KiB);
images, audio, binary resource contents and other content types are
replaced by a placeholder.

## Resources and prompts

When a server says in `initialize` that it offers resources or prompts, the
kernel adds four tools for it: `mcp__<server>__list_resources` (resources
and URI templates), `mcp__<server>__read_resource` (`uri`),
`mcp__<server>__list_prompts` and `mcp__<server>__get_prompt` (`name`,
`arguments` as strings). A server can act or leak data on a "read" as on
any call, so these need the server's `approval` like its other tools; with
`trust_read_only_hints = true` (the operator trusts the server's read-only
claims) they are read-only. The operator has the same through
`starlings mcp resources|read|prompts|prompt`.

## Lifecycle

- Each start runs `initialize`, `notifications/initialized`, then
  `tools/list` (with `nextCursor` pages, at most 512 tools). Servers start
  concurrently.
- The tool list (with what `initialize` said) is cached under
  `<data_dir>/mcp/.cache/`. With `[mcp] lazy = true` (the default), a server
  whose cache matches its entry is registered from the cache at boot and
  started at its first call; any change to the entry invalidates the cache.
  `starlings mcp add` and `test` fill the cache. With `lazy = false` every
  enabled server starts at boot.
- A running server stays up between calls. When it exits or its pipe
  breaks, the call in flight fails with a message saying it may not have
  completed; it is not retried. The next call restarts the server, at most
  `max_restarts` times per kernel lifetime; after that its tools report the
  limit until the kernel restarts. A start that fails before the server
  ever ran (a missing sign-in, an unreachable host) is not a restart: the
  next call tries again.
- `notifications/tools/list_changed` makes the kernel re-read `tools/list`
  and replace the server's tools at once. On stdio and HTTP+SSE it arrives
  on the session's stream; on Streamable HTTP it arrives in a response
  stream or on the standalone stream the kernel keeps open after
  `initialize` (`event_stream`, on by default; a server without one answers
  405 and nothing is kept open).
- With `[mcp] auto_reload = true` (the default) the configuration file is
  checked every two seconds. When `[mcp]` changed, servers whose entry is
  the same keep running; removed and changed ones are stopped and their
  tools withdrawn; new and changed ones are registered as at boot. A file
  that does not parse or validate changes nothing. `/reload mcp` does the
  same on demand, and `/mcp restart [NAME]` restarts servers whose entry
  did not change.
- `AgentKernelImpl::shutdown` stops every server and removes its tools.
- `kernel.mcp().status()` reports, per server: running, started on demand,
  restarts, tools, skipped tools, tools hidden by the entry's filter, the
  server's name and version, the last start time and the last error.

## Transports

| `transport` | What it is |
|---|---|
| `stdio` (default) | A sandboxed child process; newline-delimited JSON on its standard input and output |
| `http` | Streamable HTTP: one POST per message, answered with JSON or an event stream, plus an optional standalone stream |
| `sse` | The older HTTP+SSE transport (revision 2024-11-05): a long-lived `GET` event stream whose first event, `endpoint`, names the URL that takes messages by POST |

An `http` server that answers the first POST with a 4xx status (404, 405,
400) is tried once over HTTP+SSE at the same URL when `[mcp]
legacy_sse_fallback` is on (the default); set `transport = "sse"` to skip
the first attempt, or turn the fallback off to never try. The `endpoint` a
server names must be on the stream's own origin: that is the only origin
the connection is pinned to and the egress policy admitted.

## Choosing tools

`tools` (an allow-list; empty means all) and `exclude_tools` in a server's
entry decide which of its tools are registered; the four resource and prompt
tools can be excluded by name too. Hidden tools are never offered to a
model and are listed as `hidden` in the server's status. `starlings mcp
configure NAME` edits the two keys: `--disable TOOL` and `--enable TOOL`
change single tools, `--only A,B` keeps a fixed list (tools the server adds
later stay hidden), `--all` offers everything, and with no option on a
terminal it shows a numbered list to toggle. The filter is not part of what
invalidates the cached tool list.

## Presets

Hosted services with your account (Linear, Notion, Sentry, Atlassian and
more) are managed as connectors: `starlings connectors connect APP` writes
an entry with `connector = "APP"` and signs in (docs/CONNECTORS.md).

`starlings mcp presets` lists ready-made entries for well-known public
servers (`context7`, `fetch`, `filesystem`, `git`, `github`, `linear`,
`memory`, `notion`, `playwright`, `sentry`, `sequential-thinking`, `time`).
`starlings mcp add --preset PRESET [NAME] [-- ARG...]` writes the entry:
remote presets get their URL, its host on `allowed_hosts`, and OAuth or a
bearer variable; local ones run through `npx` or `uvx` with the package
registry on `allowed_hosts`. A preset is only a starting point: the result
is an ordinary entry, with the same sandbox and gate as any other.

## Sampling

A server may ask the client's model for a completion
(`sampling/createMessage`). The kernel announces the capability to a server
whose entry has `sampling = true` (the default) and answers by running the
request on a registered model provider: the entry's `sampling_provider`,
else `[mcp] sampling_provider`, else the default provider. The server's
`maxTokens` is capped by `sampling_max_tokens`; text content is passed on,
other content types are replaced by a placeholder, and requests are limited
to 64 messages. The server gets the text, the model name and the stop
reason. It cannot name tools, read the conversation or choose credentials,
and the model's answer is not added to any conversation. Each request is
logged with the server, provider, model and tokens used. Set `sampling =
false` (or `--no-sampling`) for a server that should not spend model
tokens.

## Elicitation

A server may ask the user for a few values (`elicitation/create`): a
message and a flat schema of text, number, yes/no and choice fields. With
`elicitation = true` (the default) the kernel hands the request to the
conversation host, which puts it to the user of the turn whose tool call
the server is serving, as `user_question` requests: one question per field,
with the choices offered, shown by the terminal chat, the TUI, the desktop
app, the web dashboard and ACP clients like any other question. An answer
is checked against the field's type; an empty answer skips an optional
field; `decline` (or an answer that does not fit) declines. The server is
told `cancel` when the turn's client cannot show questions (headless runs,
`-c`), when nobody answers in time, when the turn is interrupted, or when
the request cannot be tied to one running turn. The server's message is
shown with control characters made visible and is marked as coming from
the server.

A question waits inside the tool call that caused it, so the call's own
timeout (`[mcp] call_timeout_secs`) also bounds the answer; raise it for
servers that ask.

A question goes only to the turn whose tool call it belongs to. Each
`tools/call` carries a progress token (`_meta.progressToken`); a request
that names that token is routed to the agent and turn that made the call.
A request that names no token is accepted only while exactly one call is
in flight on that server, and only if that call came from an agent's turn.
The question is also refused unless the calling agent may see the server
(its `group` namespace). Otherwise the server is told `cancel` and nobody
is asked, so on a server with several users or conversations a question
never reaches another conversation. This holds in every security mode.
Sampling requests are not routed to any user: they run on the configured
provider.

## Events

With `[mcp.events] webhook_url` set, each notification a server sends
(`tools/list_changed`, `resources/list_changed`, `prompts/list_changed`,
`resources/updated` for the URIs in a server's `subscribe`, `message`, ...)
is posted to that URL as JSON:

```json
{"id": "<uuid>", "source": "mcp", "server": "notes",
 "event": "resources/updated", "at": "2026-01-01T00:00:00Z",
 "data": {"uri": "note://inbox"}}
```

`events` narrows the list (names without the `notifications/` prefix);
empty means all but `progress` and `cancelled`. With `secret_env` set, the
request carries `X-Starlings-Signature: sha256=<hex>`, the HMAC-SHA256 of
the body under that secret. The URL must be `https` (or `http` to a
loopback address); redirects are not followed, a delivery is tried once
with a 10 second timeout, and a failure is logged. Deliveries never hold a
server's connection.

## Security scan

`starlings mcp scan [NAME]` reads each entry and the tool list the server
gave the last time it started. It starts nothing and contacts nobody.

| Code | Severity | Meaning |
|---|---|---|
| `shell-command`, `downloads-code` | high | The command is a shell, or its arguments download or pipe code |
| `secret-in-entry` | high | The arguments or URL seem to hold a credential |
| `plain-http` | high (low on loopback) | The URL is not `https` |
| `tool-instructions`, `hidden-text` | high | A tool description or schema carries text that instructs the model, or invisible characters |
| `tool-changed` | high | A tool's description or schema changed since it was pinned |
| `unpinned-package` | medium | `npx`, `uvx`, ... fetches a package without a pinned version |
| `approval-none` | medium | Changing tools run without approval |
| `private-network`, `sensitive-path` | medium | The entry reaches a private address or reads a sensitive directory |
| `tool-shadowing`, `tool-added` | medium | A tool refers to another server's tools, or appeared since the pin |
| `trusts-hints`, `duplicate-tool` | low | The server's read-only marks are trusted; two servers offer the same tool name |
| `sampling`, `no-credentials`, `tools-unknown` | info | Facts worth knowing |

`--pin` records a digest of every tool's description and schema under
`<data_dir>/mcp/.pins/`; later scans report tools that changed or appeared
since. `--fail-on info|low|medium|high` makes the exit code 1 when a
finding of that severity or worse exists, for scripts; `--json` prints the
findings. `starlings_cli::mcp::security_findings` is the same scan for
other commands.

## Errors

Failures name the server, the step and what to do, with the last lines the
server wrote to standard error (or stray standard output) when it stopped:

- a command that does not exist or is not on the sandbox `PATH` (use an
  absolute path and `readonly_paths`);
- the sandbox is unavailable (bubblewrap missing, the Seatbelt or
  AppContainer self-test failed);
- the server stopped before answering `initialize`, or did not answer it
  within 20 seconds;
- HTTP 401/403 (`MCP authorization failed`, with `starlings mcp login NAME`
  or the variable to check), 404 (no MCP endpoint at the URL), 405 (an
  older HTTP+SSE-only server), a response that is not JSON;
- the egress policy refused the URL;
- a call that timed out (`[mcp] call_timeout_secs`), or a server that
  stopped during a call (not retried) or reached its restart limit.

Text that comes from a server (its error messages and standard error, the
names it reports, resources and prompts printed by `starlings mcp`) is
shown with control characters made visible (`␛` for ESC, U+FFFD for C1
and bidirectional controls), so it cannot move the cursor, clear the screen
or retitle the terminal. `--json` output keeps the exact text, escaped.

## Limits

- Requests from the server: `ping`, `sampling/createMessage` and
  `elicitation/create` are answered; `roots/list` answers an empty list (a
  server never sees agent workspaces); anything else is refused. Sampling
  passes text only and offers the server no tools.
- HTTP: only an `Authorization` bearer header (from a variable or OAuth).
  The standalone stream is not resumed with `Last-Event-ID`: after a
  dropped stream, notifications sent in the gap are missed.
- Events go out to a webhook; they do not start agent turns.
- Calls to one server are not serialized by the kernel; the server must
  handle concurrent requests or answer them in order.
- The stdio sandbox has the process sandbox's limits (Linux: address-space
  limit of 4 × `memory_mb`; macOS: memory footprint and process count
  checked by the supervisor; Windows: job memory and process limits) and is
  not part of the qualified sandbox contract.
- Windows: no network for stdio servers. No container (Docker) backend for
  MCP servers.

## Testing

`starlings-mcp-fake-server` (built with the kernel) is a small stdio server
with `echo` (read-only hint), `write_note`, `probe` (reports what the process
can see), `net` (tries a direct connection and one through the proxy),
`add_tool` (announces a list change) and `crash`, one resource and one
prompt. Sampling, elicitation, tool filters and reload are tested against
an in-memory server (`crates/kernel/src/mcp/client_side_tests.rs`); the
HTTP+SSE transport, the fallback to it, a Streamable HTTP server that
samples mid-call and announces a change on its standalone stream, the
event webhook, and the paste and device sign-ins against local servers
(`crates/kernel/tests/mcp_client.rs`). The tests in `crates/kernel/tests/mcp_client.rs` run it in the
platform's sandbox (they print `SKIP` where the sandbox cannot run, or fail
with `STARLINGS_REQUIRE_NATIVE_SANDBOX=1`), use wiremock for HTTP and a mock
authorization server for OAuth; `overhead_numbers` prints start and per-call
times. `crates/cli/tests/mcp_commands.rs` drives `starlings mcp`. To check a
setup by hand: `starlings mcp add fake -- /path/to/starlings-mcp-fake-server`.
