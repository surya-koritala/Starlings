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
| `mcp add NAME [OPTIONS] URL` | Add a Streamable HTTP server; its host goes on its allow-list |
| `mcp add-json NAME JSON` | Add one entry of an `mcpServers` block |
| `mcp import FILE\|- [--yes]` | Add every entry of an `mcpServers` (or `servers`) block, after showing what each may reach and asking |
| `mcp list`, `mcp get NAME` | Entries, network, sign-in state, cached tool count |
| `mcp test NAME` | Start the server, list its tools, time start, `tools/list` and `ping` |
| `mcp remove NAME` | Remove the entry and its stored credentials (its directory is kept) |
| `mcp enable NAME`, `mcp disable NAME` | Offer, or stop offering, its tools |
| `mcp login NAME [--no-browser]`, `mcp logout NAME` | OAuth sign-in to an HTTP server |
| `mcp resources NAME`, `mcp read NAME URI` | List and read its resources |
| `mcp prompts NAME`, `mcp prompt NAME PROMPT [KEY=VALUE...]` | List and render its prompts |

Options of `add`: `--env NAME[=VALUE]`, `--allow-host HOST`, `--allow-port
PORT`, `--readonly-path PATH`, `--memory-mb N`, `--bearer-token-env
NAME[=VALUE]`, `--oauth`, `--client-id ID`, `--client-secret-env NAME`,
`--scope SCOPE`, `--callback-port PORT`, `--approval none|user|administrator`,
`--trust-read-only-hints`, `--group GROUP`, `--disabled`, `--replace`,
`--no-test`. Every command takes `--config FILE` and, where it prints data,
`--json`. In a session, `/mcp` shows each server's state.

## Configuration

```toml
[mcp]
max_restarts = 3          # restarts after a crash before the server stays down
call_timeout_secs = 600   # one tools/call
lazy = true               # start servers with a cached tool list at their first call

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

# A remote server over Streamable HTTP with a bearer token.
[[mcp.servers]]
name = "docs"
transport = "http"
url = "https://mcp.example.com/mcp"
bearer_token_env = "DOCS_MCP_TOKEN"          # the token is read from this variable (or the credential store)
allowed_hosts = ["mcp.example.com"]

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
| `type: "sse"` | refused: the older HTTP+SSE transport is not supported |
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
   URL and opens the browser (`--no-browser` only prints it);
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
- **HTTP servers** are contacted only when the URL's host and port pass the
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
- `notifications/tools/list_changed` marks the list stale; the next call
  to that server re-reads `tools/list` and replaces the server's tools.
- `AgentKernelImpl::shutdown` stops every server and removes its tools.
- `kernel.mcp().status()` reports, per server: running, started on demand,
  restarts, tools, skipped tools, the server's name and version, the last
  start time and the last error.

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

- Requests from the server are refused except `ping`: no sampling, roots or
  elicitation.
- HTTP: Streamable HTTP only (no HTTP+SSE transport); no standalone GET event
  stream, so a list change on an HTTP server is seen only when it arrives in
  a response stream; only an `Authorization` bearer header (from a variable
  or OAuth).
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
prompt. The tests in `crates/kernel/tests/mcp_client.rs` run it in the
platform's sandbox (they print `SKIP` where the sandbox cannot run, or fail
with `STARLINGS_REQUIRE_NATIVE_SANDBOX=1`), use wiremock for HTTP and a mock
authorization server for OAuth; `overhead_numbers` prints start and per-call
times. `crates/cli/tests/mcp_commands.rs` drives `starlings mcp`. To check a
setup by hand: `starlings mcp add fake -- /path/to/starlings-mcp-fake-server`.
