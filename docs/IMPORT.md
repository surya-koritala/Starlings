# Importing from another agent

`starlings import` brings over what another coding agent has learned on this
computer: its skills, its memory, its user-level instruction files and its MCP
servers. Nothing it brings is trusted or switched on until you enable it.

```bash
starlings import claude-code --dry-run   # show what would be imported
starlings import claude-code             # import it
starlings import codex | openclaw | cursor
starlings migrate --dry-run              # every agent found here, the same options
starlings migrate                        # import from all of them
```

`--home DIR` reads another home directory and `--project DIR` another project
(default: the current directory). The command opens the local data directory,
so it cannot run while another Starlings process uses it.

## What is read

| Agent | Skills | Memory and instructions | MCP servers |
|---|---|---|---|
| `claude-code` | `~/.claude/skills/*`, `.claude/skills/*` | `~/.claude/CLAUDE.md` (profile); the project's `~/.claude/projects/<project>/memory/*.md` (project) | `~/.claude.json` (user and this project), `.mcp.json` |
| `codex` | `~/.codex/skills/*`, `~/.agents/skills/*` | `~/.codex/AGENTS.md`, `~/.codex/memories/*.md` (profile) | `~/.codex/config.toml` `[mcp_servers]` |
| `openclaw` | `~/.openclaw/skills/*`, `~/.openclaw/workspace/skills/*` | `USER.md`, `AGENTS.md`, `SOUL.md`, `MEMORY.md`, `memory/*.md` of the workspace (profile) | `openclaw.json` |
| `cursor` | `~/.cursor/skills/*`, `.cursor/skills/*` | `.cursor/rules/*.md(c)`, `.cursorrules` (project) | `~/.cursor/mcp.json`, `.cursor/mcp.json` |

`~/.clawdbot` and `~/.moltbot` are read when `~/.openclaw` is absent.

Not read: credential files (`.env`, `auth.json`, keychains), MCP environment
variable values and headers, and Codex's memory database, whose format is not
documented. The project's own `AGENTS.md` and `CLAUDE.md` are not imported
either: Starlings reads them at the start of every session.

## What it becomes

- **Skills** install from their directories in the Agent Skills format,
  source `imported`, unsigned, untrusted and **disabled**. Read one with
  `starlings skill show NAME` and switch it on with `starlings skill enable
  NAME`; it then restricts each turn that loads it to the tools it declares,
  until you `starlings skill trust NAME`. A name Starlings already uses is
  not replaced.
- **Memory and instruction files** are split into entries (bullets and
  paragraphs; front matter and headings dropped) and stored as unverified
  memory with source `import (<agent> <file>)`, confidence 50: user-level
  files into your profile, project files into the project's memory. They
  reach prompts only as unverified notes. `/memory pin ID` makes one trusted.
  Importing again skips entries already present.
- **MCP servers** are converted to `[[mcp.servers]]` tables and written to
  `imports/<agent>-mcp.toml` next to `config.toml`. That file is not read by
  Starlings. Review each server and copy it into `config.toml` to enable it;
  environment variables are listed by name, so their values must be in the
  environment Starlings starts in.
