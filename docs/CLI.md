# The `starlings` command

`starlings` with no arguments opens the chat; `starlings "a prompt"` (or `-c "a prompt"`,
or text piped in) runs one turn and prints the answer. `starlings --help` lists everything
below; every command takes `--help`.

Every option here has a configuration key, so a default can be set once
(`starlings config set run.worktree true`). [CONFIG_REFERENCE.md](CONFIG_REFERENCE.md) lists
every key with its default.

## Options for one run

| Option | What it does | Key |
|---|---|---|
| `-m, --model MODEL` | Use MODEL for this run | `default_model` |
| `--provider NAME`, `--base-url URL`, `--api-key KEY` | Another provider, address or key for this run (prefer the provider's environment variable to `--api-key`: arguments are visible to other processes) | `llm_provider`, `provider.base_url` |
| `--reasoning LEVEL` | `none` to `ultra`; a level the provider lacks uses the nearest one it has | `provider.reasoning_effort` |
| `-t, --toolsets A,B` | Offer only these toolsets: names from `[toolsets]`, or a tool-name prefix such as `browser` or `memory` | `run.toolsets` |
| `-s, --skills A,B` | Load these skills at the start | `run.skills` |
| `-c, --continue [NAME]` | Continue the latest conversation (this directory's first), or the one titled NAME | `sessions.scope` |
| `-r, --resume ID\|TITLE\|latest` | Resume by ID, ID prefix or title | |
| `--create-if-missing` | With a title: start that conversation if there is none | |
| `--in DIR` (`@NAME` for a project) | Work in DIR | |
| `--no-restore-cwd` | On resume, stay here instead of going back to the conversation's directory | `sessions.restore_cwd` |
| `-w, --worktree[=NAME]` | Work in a new git worktree of this repository | `run.worktree` |
| `--image PATH` | Attach an image (repeatable) | |
| `--max-turns N` | At most N model steps per turn | `budgets.max_steps` |
| `--run-budget SECONDS` | Wall-clock budget of a headless run; the model is told to wrap up first | `run.budget_seconds` |
| `--yolo` | Run with `[approvals] mode = "off"`: approval requests are answered with yes (the same as `--approvals off`) | `run.yolo` |
| `--pass-session-id` | Tell the model its conversation ID | `run.pass_session_id` |
| `--source TAG` | Record where the conversation comes from | `run.source` |
| `--usage-file PATH` | Write the run's tokens and cost as JSON | `run.usage_file` |
| `--cpu-profile PATH` | Write where start-up and the turn spent their time as JSON | `run.profile_file` |
| `--ignore-user-config` | Start from defaults, not the configuration file | |
| `--ignore-rules` | No instruction files, memory block or skill list | |
| `--safe-mode` | Both of the above, and no MCP servers, hooks, plugins, external memory, persona or skill directories | `run.safe_mode` |

An unknown option or command is answered with the nearest known one.

## Commands

| Command | What it does |
|---|---|
| `starlings config get\|set\|unset\|list\|edit\|path\|env-path\|check\|migrate\|reference` | Read and change any key; `set` keeps a change only when the whole file still loads; `edit` opens `$VISUAL`/`$EDITOR` and checks the result |
| `starlings setup [SECTION]` | Provider, key and model; with a section name (`display`, `sessions`, `run`, `logging`, ...) go through that table key by key |
| `starlings doctor [--call] [--fix] [--ack CHECK] [--json]` | Checks with a fix each; `--fix` makes the repairs that need no decision |
| `starlings sessions list\|rename\|export\|import\|delete\|prune\|archive\|pin\|stats\|optimize\|repair\|recover\|set-journal-mode\|compress` | Saved conversations. `export --format json\|markdown\|trajectory [--max-tokens N]`; `compress FILE.jsonl` shrinks trajectories to a token budget; `prune --older-than DAYS` keeps pinned ones; `recover` copies every readable row of a damaged database into a new file |
| `starlings resume [ID\|TITLE]` | Continue a conversation (the latest without a name) |
| `starlings usage [--days N] [--provider ID] [--model ID] [--account]` | Tokens and cost per model over days, and the rate limits the provider last reported in its replies; `--account` also asks the provider about the account's credit or balance (OpenRouter and DeepSeek publish this) |
| `starlings insights [--days N]` | Conversations, models, tools, busiest days and hours |
| `starlings worktree list\|prune\|restore` | Worktrees made by `-w` |
| `starlings tools list\|enable\|disable` | Which tools are registered (`run.disabled_tools`) |
| `starlings checkpoints list\|stats\|clear` | File checkpoints of saved conversations |
| `starlings status [--deep]`, `starlings dump [--show-keys]` | The setup at a glance; as text for a bug report (keys hidden unless asked) |
| `starlings logs [-n N] [-f] [--level L] [--since 1h] [--session ID]` | The log file (`[logging]`: level, rotation) |
| `starlings prompt-size` | Bytes of the system prompt and of the tool definitions |
| `starlings debug share\|delete` | A report with keys and the home directory removed; kept locally, or uploaded only to the server named by `debug.share_url` or `--url` |
| `starlings project create\|ls\|rm\|use` | Named directories, used as `--in @NAME` |
| `starlings verify [PATH]` | Find a project's build and test commands and run them |
| `starlings lsp list\|check FILE` | Diagnostics from installed language servers (`[lsp]`) |
| `starlings clipboard image --out FILE` | Save the clipboard's image |
| `starlings completion bash\|zsh\|fish\|powershell` | Shell completion script |
| `starlings console` | A prompt for these commands |
| `starlings import AGENT [--sessions]` | Skills, memory, MCP servers and (with `--sessions`) conversations of another agent ([IMPORT.md](IMPORT.md)) |
| `starlings migrate [AGENT] [--dry-run]` | `import` for every agent found (Claude Code, Codex CLI, OpenClaw, Cursor) |
| `starlings skin list\|use\|set`, `starlings pets list\|use\|off` | The chat's colours and mascot (`[chat]`) |
| `starlings secrets onepassword\|bitwarden\|status` | Check `op` / `bw`, test-read references and write them to `[secrets]`; values are never shown |
| `starlings slack manifest` | The Slack app manifest the gateway needs ([GATEWAY.md](GATEWAY.md)) |
| `starlings approvals suggest [--apply [--yes]]` | Always-allow rules for calls approved again and again in saved conversations: exact words only, except build and test subcommands (`cargo test *`, `npm run SCRIPT *`); never for `.git`, `.env` or `.starlings`; `--apply` asks for each rule |
| `starlings computer-use install\|status\|doctor\|permissions` | Computer use ([COMPUTER_CONTROL.md](COMPUTER_CONTROL.md)) |
| `starlings desktop [--app PATH]` | Open the desktop app (`[run] desktop_app`) |
| `starlings browser status\|close-profile` | Stop browsers a crashed run left behind and remove their profiles |
| `starlings profile rename\|purge-identity\|migrate-identity` | Rename a profile; remove or move its stored keys, receipt signing key, MCP sign-ins and gateway pairings |
| `/backup export [DIR]`, `/backup import FILE\|BUNDLE` (in the chat) | A portable bundle from an online snapshot; a conversation file joins now, a bundle is checked and the offline command given |
| `starlings update [--check] [--channel] [--no-backup] [--allow-downgrade]`, `starlings uninstall` | [INSTALL.md](INSTALL.md); an update copies the configuration and database to `<data dir>/backups` first (`updates.backup`) and refuses an older release unless allowed |

## Imported conversations

`starlings sessions import FILE.json` and `starlings sessions import claude-code|codex`
create conversations without a model call. An imported conversation works in the current
directory, or in `--workspace DIR`; a directory named in the file is shown, never used. Only
user and assistant text is kept: system messages are dropped, tool calls and their results
become quoted text, and the history starts with a note that it is untrusted.
