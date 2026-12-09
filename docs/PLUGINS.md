# Plugins

A plugin is a program that runs beside Starlings and adds one or more of:

| Kind | What it adds | Selected by |
|---|---|---|
| `tools` | Tools agents can call, as `mcp__<plugin>__<tool>` | enabling the plugin |
| `commands` | Slash commands in the chat (`/name`) | enabling the plugin |
| `hooks` | Operator hooks around tool calls and turns ([HOOKS.md](HOOKS.md)) | enabling the plugin |
| `provider` | A model provider | `llm_provider = "plugin:<name>"` |
| `platform` | A chat platform of the gateway ([GATEWAY.md](GATEWAY.md)), named `plugin:<name>` | `starlings gateway`; pair with `starlings gateway pair plugin:<name>` |
| `memory` | An external memory provider ([MEMORY.md](MEMORY.md#external-memory-providers)) | `[external_memory] provider = "plugin:<name>"` |
| `voice` | Text to speech and/or speech to text ([VOICE.md](VOICE.md#voice-plugins)) | `[voice.tts] provider = "plugin:<name>"`, `[voice.stt] provider = "plugin:<name>"` |
| `skills` | Skills in the plugin's `skills/` directory | enabling the plugin |
| `pages` | Pages of the web dashboard (`[[pages]]`), served sandboxed under `/plugins/<name>/<page>` | enabling the plugin |
| `context` | A context engine: writes compaction summaries and may rewrite each model call's messages | `[context] engine = "plugin:<name>"` |
| `delegation` | A backend sub-agents run on | `[delegation] backend = "plugin:<name>"` |

The program speaks JSON-RPC 2.0 on its standard input and output, one
message per line: MCP for tools, plus a few methods under `starlings/` for
everything else. Any language works; the examples are Python with the
standard library only. An existing MCP server is a tools plugin as it is:
give it a `plugin.toml`, or add it with `starlings mcp add` ([MCP.md](MCP.md)).

Why processes and not in-process code: a plugin has to call a provider's
API, keep a socket to a chat service or wrap a command-line tool in the
language its author already uses. A separate process does all of that and is
contained by the process sandbox Starlings already has. Every plugin program
is started as an MCP server, so it runs in the sandbox with only the network,
variables and paths it was granted; its tools go through the syscall gate
like any other tool; a hook it declares can deny but never approve, and one
declared with `rewrite = true` may change a call's arguments or result, the
rewritten call going through the whole gate again (docs/HOOKS.md).

## Commands

```bash
starlings plugin list [--json]
starlings plugin search [QUERY] [--kind KIND] [--index INDEX]
starlings plugin install NAME|DIR|GIT_URL[#SUBDIR] [--disabled] [--yes] [--grant-path PATH]... [--grant-env NAME]... [--force] [--index INDEX]
starlings plugin show NAME
starlings plugin enable NAME | disable NAME
starlings plugin update [NAME] [--check] [--yes] [--grant-path PATH]... [--grant-env NAME]...
starlings plugin remove NAME
starlings plugin validate DIR          # check a plugin directory and scan it
starlings plugin adopt NAME            # accept files edited in place
starlings plugin new NAME [--dir DIR]  # write a starter plugin
starlings plugin index list|add SOURCE|remove SOURCE
starlings plugin browse [INDEX] [--kind KIND] [--page N] [--limit N]
starlings plugin check-updates [NAME]   # update --check
starlings plugin doctor [NAME]          # programs, files, grants, the sandbox
starlings plugin capabilities [NAME]    # what each plugin adds and was granted
starlings plugin config NAME [KEY VALUE...] [--unset KEY]   # [plugins.NAME]
starlings plugin pack NAME|DIR [--out FILE]   # one .splugin.json; install takes it
starlings plugin export [--out FILE]
starlings plugin import FILE [--enable] [--yes] [--grant-env NAME]...
starlings plugin idle-tasks [list] | run [PLUGIN/]TASK | due
```

`search` shows the best 50 matches (`--limit N`) and how many there are.
`import` grants each plugin exactly as `install` would (its request, the
security mode and your own `--grant-env`, `--grant-path` and
`[plugins.NAME]`); a grant written in the file can only narrow that, and
imported plugins start disabled unless `--enable` is given.

`install NAME` looks the name up in the configured indexes; a directory or a
git URL installs directly. Every install is scanned first (see
[Scan](#scan)). Changes apply from the next start of a session or the
gateway. In the chat, `/plugins` lists what is installed and the commands
plugins add; `/help` lists plugin commands too.

## The manifest

`plugin.toml` at the top of the plugin's directory:

```toml
name = "weather"            # 1-32 bytes: a-z, 0-9, '-', single '_'
version = "1.2.0"           # semantic version
description = "Forecasts from a weather service"
license = "Apache-2.0"
# kinds = ["tools"]         # left out: derived from the sections present
# protocol = "mcp"          # a plain MCP server (tools only); default "starlings"

[run]                       # the program; `{plugin_dir}` is its directory
command = "python3"         # on PATH, ./relative to the plugin, or absolute
args = ["{plugin_dir}/main.py"]
env = ["WEATHER_API_KEY"]   # variables it asks for
allowed_hosts = ["api.weather.example"]
allowed_ports = []          # empty: 80 and 443
readonly_paths = []         # host paths it asks to read
memory_mb = 256
# approval = "none"         # approval its changing tools ask for
# trust_read_only_hints = false
# url = "https://mcp.example/sse"   # instead of a program: a remote MCP server
# bearer_token_env = "EXAMPLE_TOKEN"

[[commands]]
name = "forecast"
description = "Tomorrow's forecast for a city"
# prompt = "Get the forecast for {args}"   # a prompt template needs no program

[[hooks]]
event = "pre_tool_use"      # pre_tool_use, post_tool_use, turn_end, session_start
tool = "run_command"
command = ["python3", "{plugin_dir}/hook.py"]
timeout_ms = 2000
# rewrite = true            # may reply with changed arguments (pre) or result (post)

[provider]                  # llm_provider = "plugin:weather"
models = ["weather-1"]
context_window = 8192
tools = false

[platform]                  # a gateway chat platform
edits = true
buttons = false
max_len = 4000

[memory]                    # [external_memory] provider = "plugin:weather"
description = "What it remembers and where"

[voice]                     # [voice.tts] / [voice.stt] provider = "plugin:weather"
tts = true                  # answers starlings/voice/speak
stt = true                  # answers starlings/voice/transcribe
max_chars = 4000            # longest text of one speak request
timeout_secs = 120
```

## What a plugin may use: request and grant

Everything under `[run]` that reaches outside the plugin (variables, hosts,
ports, readable paths, the approval policy and trust in read-only hints) is a
**request**. The user decides what is granted:

- `plugin install` shows the request. The grant is recorded with the plugin
  in `installed.toml` and shown by `plugin show` (`asks` and `granted`).
- With `[security] mode = "open"` (the default) the request is accepted
  without a prompt and recorded. With `mode = "guarded"` the install asks
  (`--yes` accepts; without a terminal and without `--yes` nothing is
  installed), and the manifest's `approval` and `trust_read_only_hints` count
  only when the user sets them under `[plugins.<name>]`.
- Readable paths are granted only explicitly, in both modes: `--grant-path
  PATH` at install, or `readonly_paths` under `[plugins.<name>]`. A plugin
  can always read its own directory. A request alone never reaches
  Starlings' data and configuration directories, `~/.ssh`, `~/.aws`,
  `~/.gnupg`, other credential stores and keychains, or a directory that
  holds one of them (such as the home directory).
- Variables are granted only by name, in both modes: `--grant-env NAME` at
  install or update, or `env` under `[plugins.<name>]`. Without a name a
  plugin receives only `LANG`, `LC_*`, `TZ`, `TERM`, `COLORTERM`,
  `NO_COLOR`, `HOME`, `USER`, `PATH` and `TMPDIR`. Any other variable can
  hold a secret (`DATABASE_URL`, a DSN, a webhook URL), so the install lists
  the requested ones it did not grant together with the exact
  `starlings plugin update NAME --grant-env ...` command that grants them.
- The program runs with the part of its request that was granted, at install
  or in the configuration, never more. An update keeps the grant and never
  widens it silently: what the new version asks for beyond it is shown; open
  mode then records it, guarded mode asks (`--yes` accepts) and otherwise
  keeps the earlier grant. An automatic update never prompts.

```toml
[plugins.weather]            # the user's grants for one plugin
env = ["WEATHER_API_KEY"]
allowed_hosts = ["api.weather.example"]
readonly_paths = ["/srv/maps"]
# approval = "user"
# trust_read_only_hints = true
```

### More sections

```toml
[[pages]]                   # a dashboard page: an HTML file of the plugin
name = "board"
title = "Task board"
file = "pages/board.html"

[context_engine]            # [context] engine = "plugin:NAME" selects it
compact = true              # write compaction summaries
assemble = false            # rewrite the messages of each model call

[delegation]                # [delegation] backend = "plugin:NAME" selects it
models = ["helper-1"]       # same methods as [provider]

[[idle_tasks]]              # periodic work, run by the gateway
name = "refresh-cache"
every_minutes = 60
```

A page is served with a sandboxing content security policy: it runs in an
opaque origin with no access to the dashboard's token or storage and no
network; `/plugins` lists the pages of enabled plugins. A context engine's
summary replaces the model-written one (the lossless spill is kept, and the
kernel still decides when to compact and what stays pinned); its assembled
messages are what one model call sends, never what is stored. Sub-agents on
a delegation backend still send every tool call through this kernel's gate.
The gateway runs due idle tasks once a minute and `[plugins] auto_update`
on its period.

## Protocol

Requests the program answers, besides MCP's `initialize`, `ping`,
`tools/list` and `tools/call`:

| Method | Params | Result |
|---|---|---|
| `starlings/command/run` | `name`, `args` | `{"text": ...}` to show, or `{"prompt": ...}` to run as a turn |
| `starlings/provider/models` | `{}` | `{"models": [{"id", "context_window"}]}` |
| `starlings/provider/complete` | `model`, `messages` (role, content, tool calls), `tools`, `options` | `content`, `tool_calls` (`id`, `name`, `arguments`), `finish_reason`, `usage` (`input_tokens`, `output_tokens`), `model` |
| `starlings/platform/poll` | `{}` | `{"events": [{"type": "message"\|"button", "chat", "user", "text"\|"data"}]}` |
| `starlings/platform/send` | `chat`, `text`, `buttons` | `{"id": ...}` |
| `starlings/platform/edit` | `chat`, `id`, `text`, `buttons` | `{}` |
| `starlings/memory/prefetch` | `session`, `query`, `user_id`, `top_k` | `{"text": ...}` or `{"text": null}` |
| `starlings/memory/sync` | `session`, `user`, `assistant`, `user_id` | `{}` |
| `starlings/voice/speak` | `text`, `voice`, `model`, `format`, `speed_percent` | `audio` (base64), `format` |
| `starlings/voice/transcribe` | `audio` (base64), `file_name`, `mime`, `model`, `language`, `prompt` | `text`; optionally `language`, `duration` (seconds), `segments` (`start`, `end`, `text`) |
| `starlings/memory/reset` | `{}` | `{}` (`starlings memory reset`) |
| `starlings/context/compact` | `conversation`, `transcript`, `focus`, `max_tokens` | `{"text": ...}` or `{"text": null}` to leave it to the model |
| `starlings/context/assemble` | `conversation`, `messages` | `{"messages": [...]}` or `{"messages": null}` |
| `starlings/idle/run` | `name` | `{"text": ...}` |

The kernel sends these only to plugins, never on behalf of an agent: an
agent reaches a plugin only through its tools and the gate (an agent's
`text_to_speech` or `transcribe_audio` call that names a voice plugin is
served by it after the gate admitted that call). Text a plugin
returns is shown as inert data (escape sequences are made visible), and a
provider's replies are checked like any adapter's: a reply with neither text
nor tool calls is an error, not an empty answer.

## Indexes

An index lists plugins and skills. It is a JSON or TOML document:

```json
{
  "schema": 1,
  "name": "my-index",
  "repository": "https://github.com/OWNER/REPO",
  "plugins": [{"name": "weather", "version": "1.2.0", "description": "...",
               "kinds": ["tools"], "source": "plugins/weather"}],
  "skills": [{"name": "tidy-notes", "version": "1.0.0", "description": "...",
              "category": "productivity", "source": "skills/tidy-notes"}],
  "bundles": [{"name": "writing", "description": "...", "skills": ["tidy-notes"]}]
}
```

A `source` is a git URL (`URL#SUBDIR`) or a path relative to the index (or,
for an index served over HTTP, to its `repository`).

Catalog sources read public listings as indexes:

| Location | What it lists | Installs |
|---|---|---|
| `builtin` | The bundled plugins `disk-cleanup` and `security-guidance` | from the binary |
| `mcp-registry[:URL]` | The official MCP server registry: every server with a streamable HTTP endpoint (`url`) or an npm (`npx`) or PyPI (`uvx`) package | a manifest written at install, then the usual scan and grant (the package host is part of the request) |
| `github-topic:TOPIC` | Public repositories with that topic (the search API's first 1,000) | a repository with a `plugin.toml` |
| `clawhub[:URL]`, `skills.sh[:URL]` | Public skill registries (skills hub sources, searched live) | the skill's text, audited like any skill |

A listing is fetched once and kept for `[plugins] catalog_cache_hours`
(default 24) in the user cache directory (`STARLINGS_CATALOG_CACHE`
overrides it). Nobody waits for it: a session, the gateway and the dashboard
start a refresh in the background when the copy is old (a detached
`starlings plugin catalog-refresh LOCATION`, which also refreshes it on
request). Until the first fetch ends, a search answers from the other
indexes at once with the line `registry still loading (N%)`; after that an
old copy answers while a new one is fetched. Measured on 2026-12-09: the MCP registry listed 87,263
servers (their latest versions), of which 81,235 are runnable this way and
listed by `starlings plugin browse mcp-registry` (the first fetch took about
40 seconds, a search from the cache under a second); a ClawHub search
returned up to 50 of its more than 39,500 skills. An index location in
`[plugins] indexes` or `[skills] sources` is a URL of such a document, a git
repository or a directory; a repository or directory without `index.json` or
`index.toml` is read from its layout (`plugin.toml`, `plugins/*/plugin.toml`,
`*/plugin.toml`, `skills/[CATEGORY/]*/SKILL.md`). The default index is
`index.json` at the top of the Starlings repository.

```toml
[plugins]
enabled = true          # load installed plugins
# dir = "/srv/starlings/plugins"   # default ~/.starlings/plugins (per profile); also STARLINGS_PLUGINS_DIR
indexes = ["https://raw.githubusercontent.com/surya-koritala/Starlings/main/index.json", "builtin", "mcp-registry"]
scan = "warn"           # warn, block or off
auto_update = false     # fetch every plugin again when a session or the gateway starts
auto_update_hours = 24  # at most this often (the gateway also on this period)
catalog_cache_hours = 24
```

## Scan

Before a plugin or a skill is stored, its text files are scanned for prompt
injection (instructions to ignore rules, role overrides, hidden comments),
exfiltration (uploads of secrets, image beacons, drop sites), credential
access (key files, environment dumps, embedded private keys) and destructive
commands. The verdict is `safe`, `caution` or `dangerous` with each finding's
file, line and rule. `scan = "warn"` (default) installs and shows the
findings, `"block"` refuses a dangerous one unless `--force` is given, `"off"`
skips the scan. The scan is a reader's aid, not the security boundary: the
grant, the sandbox and the gate are.

## Examples

`examples/plugins/` has one plugin of each kind, each small enough to read in
a minute: `word-count` (tools), `standup` (commands, prompt templates with no
program), `no-force-push` (hooks), `echo-model` (provider), `loopback-chat`
(platform), `recall-notes` (memory), `beep-voice` (voice) and `writing-kit`
(skills). They are
listed in the repository's `index.json`, so `starlings plugin search` finds
them and `starlings plugin install word-count` installs one.

Bundled with the binary (index `builtin`): `disk-cleanup` (`/disk-usage`
and `/disk-cleanup`, a skill that measures and removes only regenerable data,
each removal through the gate and its approvals) and `security-guidance`
(hooks that refuse piping downloads into a shell, world-writable modes,
writes to block devices and force pushes, and note disabled TLS checks,
credentials and unsafe deserialization in written files; `/security-review`
and its skill).

`starlings-plugin-example` (built from `crates/plugins`) is one program that
answers every kind; the tests start it in the process sandbox.

## Remote configuration

A team can keep shared settings on a server:

```toml
[config_backend]
url = "https://config.example/starlings.toml"
bearer_token_env = "STARLINGS_CONFIG_TOKEN"   # optional
refresh_hours = 1                              # 0: every start
```

`starlings config pull` fetches the document into `remote-config.toml`
beside the configuration file (only when it is valid configuration; the old
copy is kept otherwise), and sessions and the gateway refresh it when it is
older than `refresh_hours`. The local file always wins: the remote document
only fills in keys the local file leaves unset, and it cannot name another
backend. The address must be `https://` (or `http://` to exactly
`localhost`, `127.0.0.1` or `[::1]`), may not carry a user name or password,
and redirects are not followed.

Until you trust it, a remote document can only set the model, budgets,
memory, orchestrator, model and display settings, the time zone and skill
curation: everything that could run a program, reach an address or raise a
privilege (hooks, MCP servers, the security and approval modes, the
permission profile, plugins, providers and their addresses, run and sandbox
settings, paths, skill sources and directories) is held, and `config pull`
lists it. `starlings config trust-remote` trusts the fetched document as it
is; a changed document is held again until trusted.

## Limits

- Plugin programs need the process sandbox of the platform (Linux bubblewrap,
  macOS Seatbelt, a Windows AppContainer); where it is unavailable a plugin's
  program does not start and the plugin's other parts still load.
- A plugin platform has no file attachments yet. It is named
  `plugin:<name>`, so its owner, pairing and user identities are its own;
  only the paired owner can talk to it (no allow-list yet), and a plugin
  named like a built-in platform does not start.
- There is no signature on plugins: trust comes from where you install them
  from, the grant and the sandbox. The digest recorded at install refuses a
  plugin whose files changed in place until `plugin adopt`.
