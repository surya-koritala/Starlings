# The terminal chat

`starlings` opens the full-screen chat; `starlings --plain` is the line REPL.
Both, and the desktop and web chat, run the same slash commands
(`crates/cli/src/commands.rs` and `crates/cli/src/slash/`). `/help [TEXT]`
lists them, filtered by `TEXT`; Ctrl+P (or `/palette`) picks one from a list.

## Typing

| Input | What it does |
|---|---|
| `/COMMAND …` | a slash command |
| `!COMMAND` | runs a shell command in the workspace; its output goes to the agent with your next message (`chat.shell`, `chat.shell_timeout_secs`) |
| `@path`, `@url` | adds the file's or page's text (an image as an image) to the message (`chat.references`, `chat.reference_max_bytes`) |
| Ctrl+G, `/prompt`, `/compose` | writes the message in your editor (`chat.editor`, else `$VISUAL`, `$EDITOR`, `vi`) |
| Ctrl+V, `/paste` | attaches the image on the clipboard; `/image PATH` attaches a file |
| Esc Esc, `/rewind browse` | picks an earlier prompt to edit and send again (`/rewind prompt N --fork` keeps the original) |
| `/model` | picks a model of the provider; `/model MODEL` or `/model PROVIDER:MODEL` switches directly |
| `/skills browse [CATEGORY]` | picks a skill of the hub: Enter installs it, or audits one already installed |
| `/plugins` | picks a plugin to turn on or off (from the next start), or a plugin command to fill the input |
| Ctrl+T | push to talk: runs `/voice`, which records a spoken message and sends it (`chat.push_to_talk`) |

A message typed while a turn runs steers it, waits in the queue or interrupts
it, as `chat.busy` (`/busy`) says.

## Work that runs by itself

| Command | What it does |
|---|---|
| `/queue PROMPT`, `/q` | runs PROMPT after the current turn; `/queue list|edit N TEXT|rm N|move A B|clear` |
| `/goal TEXT` | a goal the agent keeps working on turn after turn until it says it is done; `/goal status|pause|resume|clear`, at most `chat.goal_max_turns` turns (0: no limit) |
| `/loop [EVERY] PROMPT [--times N] [--until TEXT]` | repeats a prompt; `/loop status|pause|resume|stop` |
| `/bg PROMPT` | runs PROMPT in a background conversation; its answer is shown when it ends |
| `/btw QUESTION` | answers a side question in a separate conversation, without touching the running turn |
| `/steer TEXT`, `/stop`, `/pause` | steer, stop or hold the work |
| `/agents`, `/tasks` | the agents as a tree (each sub-agent under the agent that started it) and background work; Enter on one opens its controls: open (its latest messages), pause, resume, stop, kill. `/agents list` prints the tree as text |
| `/processes`, `/ps` | the background commands the agent started; `/processes show ID`, `/processes kill ID`. The running ones are also shown above the input (`chat.process_dock`) |

The goal, the loop, queued prompts, background work, attachments and the
agent's todo list are shown above the input.

## Commands of features that are not in every build

`/voice`, `/wake`, `/plugins`, `/moa`, `/kanban`, `/suggestions`,
`/blueprint`, and the messaging-gateway commands (`/handoff`, `/restart`,
`/sethome`, `/topic`, `/footer`, `/mute`, `/start`) go to an extension
(`crates/cli/src/slash/ext.rs`). A build without the feature answers
"… is not available in this build" and names what there is instead.

## `[chat]` settings

Every key has a slash command that changes it for the session; `--save` on
that command, or `/config set chat.KEY VALUE`, writes it to the configuration
file. `/config` shows the values in use.

| Key | Default | Command |
|---|---|---|
| `editor` | `""` (`$VISUAL`, `$EDITOR`, `vi`) | `/config set chat.editor` |
| `skin` | `"default"` | `/skin` |
| `timestamps` | `false` | `/timestamps`, `/ts` |
| `statusbar` | `true` | `/statusbar`, `/sb` |
| `battery` | `false` | `/statusbar battery on` |
| `verbose` | `"all"` (`off`, `new`, `all`, `verbose`) | `/verbose` |
| `reasoning` | `"summary"` (`hide`, `summary`, `full`) | `/reasoning show|hide|full` |
| `bell` | `false` | `/config set chat.bell true` |
| `notify` | `false` (desktop notification, OSC 9) | `/config set chat.notify true` |
| `mouse` | `false` (mouse wheel scrolls the chat) | `/config set chat.mouse true` |
| `inline_images` | `"auto"` (`iterm`, `kitty`, `off`) | `/config set chat.inline_images` |
| `busy` | `"steer"` (`queue`, `steer`, `interrupt`) | `/busy` |
| `process_dock` | `true` | `/config set chat.process_dock false` |
| `push_to_talk` | `"ctrl+t"` (`ctrl+CHAR`, `alt+CHAR`, `f1`..`f12`; empty: off) | `/config set chat.push_to_talk` |
| `shell` | `true` | `/config set chat.shell false` |
| `shell_timeout_secs` | `0` (no limit) | `/config set chat.shell_timeout_secs` |
| `references` | `true` | `/config set chat.references false` |
| `reference_max_bytes` | `1048576` | `/config set chat.reference_max_bytes` |
| `goal_max_turns` | `0` (no limit) | `/config set chat.goal_max_turns` |
| `autoprune_days` | `0` (keep all) | `/autoprune` |
| `pet` | `""` | `/pet` |
| `personality` | `""` | `/personality` |
| `[chat.quick_commands]` | none | `/NAME` runs the text (a prompt or `!command`) |
| `[chat.personalities]` | none | `/personality NAME` adds the text to the system prompt |
| `[chat.bundles]` | none | `/NAME` turns these skills on together |
| `[chat.skins.NAME]` | none | tone name to SGR parameters, over the default skin |

Approvals are not a `[chat]` key: `/approvals manual|smart|off`, `/yolo` and
the kept rules change the `[approvals]` settings the conversation hub uses for
every client ([APPROVALS.md](APPROVALS.md)), and `--save` writes that table.
`a` at an approval prompt keeps that exact call (same tool, same arguments) as
an `always` rule for this workspace; `/approvals allow TOOL WORD… *` keeps
commands starting with those words, `/approvals allow TOOL path PATH` a
workspace path and what is under it; `/approvals forget` drops them. Kept rules
are saved at once. The hub answers on your behalf only through these settings;
the kernel checks that answer and the call exactly as if you had typed it, and
a call that needs an administrator is always shown. A kept rule never answers
a sub-agent's call, matches whole command words or whole path components, and
never covers a call with a sandbox escalation, another working directory, a
background job or a terminal.

Everything the model, a tool or a shell command prints is shown with its
control characters made inert.

The agents overlay, the skills hub and plugin pickers, `/ps` and `/voice` were live-tested on 2026-12-09 with claude-haiku-5-5 (line REPL).
