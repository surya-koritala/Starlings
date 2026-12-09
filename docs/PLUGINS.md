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
like any other tool; a hook it declares can only deny, never approve.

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
```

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
for an index served over HTTP, to its `repository`). An index location in
`[plugins] indexes` or `[skills] sources` is a URL of such a document, a git
repository or a directory; a repository or directory without `index.json` or
`index.toml` is read from its layout (`plugin.toml`, `plugins/*/plugin.toml`,
`*/plugin.toml`, `skills/[CATEGORY/]*/SKILL.md`). The default index is
`index.json` at the top of the Starlings repository.

```toml
[plugins]
enabled = true          # load installed plugins
# dir = "/srv/starlings/plugins"   # default ~/.starlings/plugins (per profile); also STARLINGS_PLUGINS_DIR
indexes = ["https://raw.githubusercontent.com/surya-koritala/Starlings/main/index.json"]
scan = "warn"           # warn, block or off
auto_update = false     # fetch every plugin again when a session starts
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

`starlings-plugin-example` (built from `crates/plugins`) is one program that
answers every kind; the tests start it in the process sandbox.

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
