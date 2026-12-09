# Built-in tool reference

Every tool an agent can call is a validated `ToolBinding` in the kernel's
`ToolRegistry`, and every call passes the syscall gate
(`ToolRegistry::authorize_and_acquire_call`) before a resource provider runs
it. This page lists the built-in set.

## How to read the table

- **Action** is the declared `SecurityAction`. It decides the MAC action label
  and the mandatory capability.
- **Capability** is what the agent's permission profile must grant.
- **Approval** `user` means each call needs an exact, single-use grant
  (`AgentKernelImpl::approve_tool_call`).
- **Read-only** is `ToolRegistry::is_read_only(name)`: the tool changes nothing
  and consumes nothing. Network reads count as read-only but still need
  `CAP_NET_ACCESS`. `check_inbox` is not read-only because it drains the inbox.
  An orchestrator can use this to decide what may run before a user has
  approved a plan.
- **Core** tools (`tools::CORE_TOOL_NAMES`, 20 of them) are the ones offered to
  a model by default. The others stay registered and callable; they are left
  out of the offered list to keep it small, and the model loads the ones it
  needs with `tool_search` (below). The agent messaging and delegation
  tools (`send_agent_message`, `check_inbox`, `discover_agents`,
  `delegate_task`, `complete_delegation`) are among them: they need another
  agent to talk to; `[agent] messaging_tools = true` offers them by default.
  A model is shown each tool's name,
  description and parameters; the security declaration is enforced by the
  gate and is not sent with every request.
  `ToolRegistry::set_offer_all_builtin_tools(true)` offers everything. Tools
  from MCP servers, packages and `tools.toml` are always offered.
- A tool that cannot succeed in the agent's configuration is not offered
  (`tools::SandboxView`): command tools (`run_command`, the git tools,
  `search_files`) where the sandbox runs no command or this host's process
  sandbox does not pass its self-test, the git tools where the workspace is
  not a git repository (it has no `.git` entry, and a command sees only its
  workspace), network tools where it
  reaches no host, and `web_search` where no search provider is configured or
  the sandbox cannot reach it. In a turn, tools are also left out when
  nobody could make them succeed: a tool that needs an approval when no
  surface can give one (a headless run: `git_commit`, and `run_command`
  unless `[sandbox.contained_commands] approve` covers it), unless a session
  rule covers that tool; `ask_user` when no user is attached and no
  orchestrator supervises the agent (`ask_parent` and `spawn_agent` without
  a supervisor); and, under a skill restriction (a pinned or loaded
  restricted skill), every state-changing tool the skill does not declare. A
  dry-run turn keeps the approval-gated tools, since it only rehearses them.
  They stay registered; the gate still decides every call.
- An empty `path` names the workspace root in every file tool (`glob`,
  `grep`, `list_directory`, ...), as an empty `cwd` does for `run_command`.
- An argument the tool's schema declares as an array or an object, sent as
  JSON text of that type (as some models send nested values:
  `"operations": "[{...}]"` for `apply_patch`, `"args": "[\"-q\"]"` for
  `run_command`), is read as that array or object, by the gate and the tool
  alike. Text that is not that type stays text.
- A command tool's template is filled from the call's arguments, and for
  one left out, from the `default` its schema declares (`git_status`
  without `directory` inspects the workspace). A required argument that is
  missing, or a declared placeholder nothing fills, is a tool error the
  model sees; the command never runs with `{name}` in it.
- `git_status` and `git_diff` run a fixed inspection command, and
  `todo_write` only replaces the calling agent's own plan, so they are
  read-only: research mode and a restricted skill allow them.

The table is generated from the registry. After changing a declaration run:

```bash
UPDATE_TOOL_DOCS=1 cargo test -p starlings-kernel --lib tool_reference_doc
```

<!-- BEGIN GENERATED TOOL TABLE -->
| Tool | Purpose | Action | Capability | Approval | Read-only | Core |
|---|---|---|---|---|---|---|
| `annotate_preview` | Mark an element of the page in the preview pane for the user: add draws a labelled outline that stays until removed, remove takes one mark away by its id, clear removes every mark | write | CAP_FILE_WRITE | none | no | no |
| `apply_patch` | Change several files at once; if any operation fails nothing is changed | write | CAP_FILE_WRITE | none | no | yes |
| `ask_parent` | Ask the agent that gave you this task one question when you cannot proceed without it | ipc | none | none | yes | no |
| `ask_user` | Ask the user one question when you cannot proceed without their decision | ipc | none | none | yes | yes |
| `browse_url` | Fetch a URL and extract readable text content (HTML stripped) | net | CAP_NET_ACCESS | none | yes | no |
| `browser_back` | Go back one page in the browser history | browser | CAP_NET_ACCESS | none | yes | no |
| `browser_cdp` | Send one raw Chrome DevTools Protocol command to the page, for what the other browser tools cannot do (for example Network.getCookies, Emulation.setGeolocationOverride) | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_click` | Click the element with the given ref | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_dialog` | Accept or dismiss the JavaScript dialog (alert, confirm, prompt, leave-page) the page has open | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_exec` | Run JavaScript in the page as the body of an async function and return the JSON value it returns (use `return`; `await` works) | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_navigate` | Open an http(s) URL in the agent's browser | browser | CAP_NET_ACCESS | none | yes | no |
| `browser_press` | Press one key: Enter, Space, Tab, Escape, Backspace, Delete, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, Home, End, PageUp or PageDown | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_read` | Read the visible text of the page, of one iframe given its frame ref, or of one element given its ref | browser | CAP_NET_ACCESS | none | yes | no |
| `browser_screenshot` | Save a PNG of the viewport, or of one element given its ref, into the workspace | browser | CAP_NET_ACCESS | none | yes | no |
| `browser_select` | Choose an option, by value or label, in the select element with the given ref | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_snapshot` | Read the current page as an accessibility outline: one line per element with its role, name, value, state and a ref such as [ref=e12] | browser | CAP_NET_ACCESS | none | yes | no |
| `browser_type` | Replace the text of the field with the given ref; with submit, then submit its form | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_vault` | Use the logins the user saved: `list` names them (never their passwords); `fill` types one into the login form of the open page, which must be on the login's own host, and with submit also submits it | browser | CAP_NET_ACCESS, CAP_EXEC | none | no | no |
| `browser_wait` | Wait until text appears on the page, until an element (ref) is present, or for a fixed time in milliseconds | browser | CAP_NET_ACCESS | none | yes | no |
| `check_inbox` | Receive the next pending message from your agent inbox (empty if none) | ipc | none | none | no | no |
| `close_terminal` | Close a terminal pane of the app window | write | CAP_FILE_WRITE | none | no | no |
| `complete_delegation` | Mark a task delegated to you (by its task_id) as completed | ipc | none | none | no | no |
| `computer_click` | Click at display coordinates (left button unless `button` says otherwise) | computer_use | CAP_COMPUTER_USE | user | no | no |
| `computer_key` | Press one key or chord, for example enter, tab, escape or ctrl+s | computer_use | CAP_COMPUTER_USE | user | no | no |
| `computer_move` | Move the pointer to display coordinates | computer_use | CAP_COMPUTER_USE | user | no | no |
| `computer_screenshot` | Capture the whole isolated display as a PNG | computer_use | CAP_COMPUTER_USE | user | no | no |
| `computer_type` | Type text with the keyboard into whatever has focus on the display | computer_use | CAP_COMPUTER_USE | user | no | no |
| `create_directory` | Create a directory (and parent directories if needed) | write | CAP_FILE_WRITE | none | no | no |
| `create_file` | Create a new file with the given content | write | CAP_FILE_WRITE | none | no | no |
| `delegate_task` | Delegate a task to another agent by id; returns a task_id you can poll with delegation_status | ipc | none | none | no | no |
| `delegation_status` | Check a delegated task's status by task_id (pending/in_progress/completed/failed/unknown) | ipc | none | none | yes | no |
| `delete_file` | Delete a file | delete | CAP_FILE_DELETE | user | no | yes |
| `desktop_preview` | The app's preview pane beside this chat | write | CAP_FILE_WRITE | none | no | no |
| `desktop_project` | The app's projects | write | CAP_FILE_WRITE | user | no | no |
| `discord` | Read and take part in Discord servers as the bot | net | CAP_NET_ACCESS | none | no | no |
| `discord_admin` | Inspect and administer Discord servers as the bot | net | CAP_NET_ACCESS | none | no | no |
| `discover_agents` | List the other agents you can address (name, id, state) so you can send_agent_message or delegate_task to them by name or id | ipc | none | none | yes | no |
| `drive_preview` | Use the page in the preview pane | write | CAP_FILE_WRITE | none | no | no |
| `edit_file` | Replace exact text in a file | write | CAP_FILE_WRITE | none | no | yes |
| `execute_code` | Run a Python script in the sandbox | exec | CAP_EXEC | user | no | no |
| `focus_pane` | Bring a pane of the app window forward: chat (the message box), conversations, memory, skills, mcp, terminal or preview | write | CAP_FILE_WRITE | none | no | no |
| `git_commit` | Commit tracked changes with the given message (git commit -a -m) | exec | CAP_EXEC, CAP_FILE_WRITE | user | no | yes |
| `git_diff` | Show the current git diff (unstaged changes) | exec | CAP_EXEC | none | yes | yes |
| `git_status` | Get the git status of a repository | exec | CAP_EXEC | none | yes | yes |
| `glob` | Find files under `path` ("." = workspace) by glob, newest first | read | none | none | yes | yes |
| `grep` | Search file contents under `path` ("." = workspace) with a regular expression | read | none | none | yes | yes |
| `gui_tour` | Walk the user through the app window | write | CAP_FILE_WRITE | none | no | no |
| `http_get` | Make an HTTP GET request to a URL | net | CAP_NET_ACCESS | none | yes | no |
| `image_generate` | Generate images from a text prompt (or edit the given input images) and save them | net | CAP_NET_ACCESS | none | no | no |
| `ipc_stat` | Inspect your local mailbox depth and capacity | ipc | none | none | yes | no |
| `kanban_attach` | Attach a file to a task: a file of your workspace (`path`) or inline bytes (`content_base64` with `filename`) | write | CAP_FILE_WRITE | none | no | no |
| `kanban_attach_url` | Attach a file to a task by http(s) URL: it is downloaded once and the task keeps the copy | net | CAP_NET_ACCESS | none | no | no |
| `kanban_attachments` | List a task's attached files: id, file name, type, size, where it came from and the stored path | read | none | none | yes | no |
| `kanban_block` | Stop work on a task you cannot finish and say why | write | CAP_FILE_WRITE | none | no | no |
| `kanban_comment` | Add a comment to a task: notes that should outlive this conversation (questions, partial findings, reasons) | write | CAP_FILE_WRITE | none | no | no |
| `kanban_complete` | Mark a task done with a short summary of what was done; tasks that waited only for it become ready | write | CAP_FILE_WRITE | none | no | no |
| `kanban_create` | Create a task on the shared task board | write | CAP_FILE_WRITE | none | no | no |
| `kanban_heartbeat` | Say you are working on a task | write | CAP_FILE_WRITE | none | no | no |
| `kanban_link` | Make one task wait for another: `child_id` stays in `todo` until `parent_id` is done | write | CAP_FILE_WRITE | none | no | no |
| `kanban_list` | List tasks of the shared task board: id, title, column, assignee, priority, and whether a running task has gone stale | read | none | none | yes | no |
| `kanban_request_changes` | Reviewer's verdict on a task in `review`: send it back to the queue with the changes that are required | write | CAP_FILE_WRITE | none | no | no |
| `kanban_request_review` | Hand a finished, self-checked task to a reviewer: it moves to `review` | write | CAP_FILE_WRITE | none | no | no |
| `kanban_show` | Read one task of the shared task board in full: body, column, assignee, the tasks it waits for and that wait for it, comments, recent history and attachments | read | none | none | yes | no |
| `kanban_unblock` | Return a blocked task to the queue: `ready` when everything it waits for is done, else `todo` | write | CAP_FILE_WRITE | none | no | no |
| `kv_directory_stat` | Access your agent-owned persistent data using kv_dir_stat | read | none | none | yes | no |
| `kv_get` | Read a value from your key-value store | read | none | none | yes | no |
| `kv_list` | Access your agent-owned persistent data using kv_list | read | none | none | yes | no |
| `kv_put` | Access your agent-owned persistent data using kv_put | write | CAP_FILE_WRITE | none | no | no |
| `kv_stat` | Access your agent-owned persistent data using kv_stat | read | none | none | yes | no |
| `list_connections` | List the hosted app connectors (Linear, Notion, GitHub, Sentry, ...) and the user's connected accounts of each, with whether each is signed in | read | none | none | yes | no |
| `list_directory` | List files and directories at the given path | read | none | none | yes | yes |
| `manage_connections` | Connect, reconnect, rename or disconnect an account of a hosted app connector (see list_connections) | net | CAP_NET_ACCESS | user | no | no |
| `memory_confirm` | Mark a memory entry as confirmed by the user, making it trusted | write | CAP_FILE_WRITE | user | no | no |
| `memory_list` | List memory entries, newest first, optionally by kind and scope | read | none | none | yes | no |
| `memory_query` | Search memory | read | none | none | yes | yes |
| `memory_retract` | Withdraw an unverified memory entry, giving the reason | write | CAP_FILE_WRITE | none | no | no |
| `memory_stat` | Access your agent-owned persistent data using stat | read | none | none | yes | no |
| `memory_store` | Save an unverified note to memory | write | CAP_FILE_WRITE | none | no | yes |
| `memory_update` | Correct an unverified memory entry's text or confidence | write | CAP_FILE_WRITE | none | no | no |
| `message_agent` | Send a message to an agent on another machine (a peer the user registered with `starlings peer add`, spoken to over A2A) and wait for its answer | ipc | CAP_NET_ACCESS | none | no | no |
| `process_input` | Type `input` into a background command started with pty or stdin (a prompt, a REPL); a newline is added unless newline is false; close ends its input | exec | CAP_EXEC | none | no | no |
| `process_kill` | Stop one of your background commands, with everything it started | exec | CAP_EXEC | none | no | no |
| `process_list` | List your background commands (run_command with background): status, exit code and the end of their output; give process_id for more output | read | none | none | yes | no |
| `process_wait` | Wait for one of your background commands to end (or, with until_output, to print something), up to timeout_secs; returns its status and the output since the last look | read | none | none | yes | no |
| `react_to_message` | Put an emoji reaction on a message of this chat, as a person would | write | CAP_FILE_WRITE | none | no | no |
| `read_file` | Read a text file | read | none | none | yes | yes |
| `read_file_bytes` | Read a bounded binary file chunk inside your workspace | read | none | none | yes | no |
| `read_terminal` | Read a terminal pane of the app window showing this chat | read | none | none | yes | no |
| `read_window_below` | Name the application window right behind the Starlings desktop window, which is usually what the user is working in | read | none | none | yes | no |
| `run_command` | Run `command` with `args` in the sandbox | exec | CAP_EXEC | user | no | yes |
| `schedule_job` | Schedule a prompt to run later or repeatedly (a cron expression, `every 30m`, `every monday at 9am`, `in 2h`), its answer optionally delivered to a chat (`telegram:<chat id>`) | write | CAP_FILE_WRITE | user | no | no |
| `search_files` | Search for files matching a pattern recursively in a directory | exec | CAP_EXEC | none | no | no |
| `send_agent_message` | Send a JSON message to another agent by its agent id | ipc | none | none | no | no |
| `session_search` | Search your earlier conversations with this user by words; pass `conversation` (an id from the results) to read one | read | none | none | yes | no |
| `session_summary` | Summarise earlier conversations with this user: the ones matching `query`, or the one named by `conversation` (an id from session_search) | read | none | none | yes | no |
| `set_theme` | Change how the app window looks: colour mode (light, dark, system), accent colour and density | write | CAP_FILE_WRITE | none | no | no |
| `show_tip` | Show a one-sentence tip bubble in the app window, pointing at a part of it (a selector from gui_tour targets) or centred | write | CAP_FILE_WRITE | none | no | no |
| `skill` | Read a skill (a reusable procedure) by name | read | none | none | yes | no |
| `skill_manage` | Manage the skills you wrote: create a draft (disabled until the user enables it), or edit, patch or delete one you wrote | write | CAP_FILE_WRITE | none | no | no |
| `skill_propose` | Draft a skill from a procedure that worked | write | CAP_FILE_WRITE | none | no | no |
| `skill_read` | Read one bundled reference file of a skill | read | none | none | yes | no |
| `spawn_agent` | Delegate one self-contained task to a sub-agent and get its result | ipc | none | none | yes | no |
| `stat_path` | Read bounded file or directory metadata inside your workspace | read | none | none | yes | no |
| `text_to_speech` | Turn text into speech and save the audio file | net | CAP_NET_ACCESS | none | no | no |
| `todo_read` | Read your todo list | read | none | none | yes | yes |
| `todo_write` | Replace your todo list (your working plan) | write | CAP_FILE_WRITE | none | yes | yes |
| `tool_search` | Load more tools by `names` or keyword `query` (neither: list them); call them from your next step | read | none | none | yes | yes |
| `transcribe_audio` | Transcribe an audio file of the workspace (speech to text) | net | CAP_NET_ACCESS | none | no | no |
| `ui_act` | Act on the element with the given ref: press (its default action), set_value (replace its text; needs value), select, focus, expand or scroll | desktop | CAP_EXEC | none | no | no |
| `ui_apps` | List the application windows you may control: window id, application, title, focus and size | desktop | CAP_EXEC | none | yes | no |
| `ui_click_at` | Last resort: click at window-relative pixel coordinates in the focused window | desktop | CAP_EXEC | none | no | no |
| `ui_focus` | Bring a window to the front and give it keyboard focus | desktop | CAP_EXEC | none | no | no |
| `ui_key` | Last resort: press one key or chord in the focused window, for example enter, tab, escape, shift+tab or ctrl+s | desktop | CAP_EXEC | none | no | no |
| `ui_locate` | Find something in a window by description using a vision model, when the accessibility outline does not show it | desktop | CAP_EXEC, CAP_NET_ACCESS | none | yes | no |
| `ui_read` | Read the text of one element given its ref | desktop | CAP_EXEC | none | yes | no |
| `ui_screenshot` | Save a PNG of a window, or of one element given its ref, into the workspace | desktop | CAP_EXEC | none | yes | no |
| `ui_tree` | Read one window as an accessibility outline: one line per element with its role, name, value, state and a ref such as [ref=u12] | desktop | CAP_EXEC | none | yes | no |
| `ui_type_text` | Last resort: type text with the keyboard into whatever has focus in the focused window | desktop | CAP_EXEC | none | no | no |
| `video_analyze` | Watch a video (a workspace path or a URL) with a model and answer a question about it | net | CAP_NET_ACCESS | none | no | no |
| `video_edit` | Edit an existing video (given by URL) as the prompt describes and save the result | net | CAP_NET_ACCESS | none | no | no |
| `video_extend` | Continue an existing video (given by URL) as the prompt describes and save the result | net | CAP_NET_ACCESS | none | no | no |
| `video_generate` | Generate a video from a text prompt, optionally starting from an image, and save it | net | CAP_NET_ACCESS | none | no | no |
| `vision_analyze` | Look at an image (a workspace path or a URL) with a vision model and answer a question about it | net | CAP_NET_ACCESS | none | no | no |
| `web_extract` | Read one or more web pages as Markdown | net | CAP_NET_ACCESS | none | no | no |
| `web_fetch` | Fetch a URL | net | CAP_NET_ACCESS | none | yes | yes |
| `web_search` | Search the web | net | CAP_NET_ACCESS | none | yes | yes |
| `write_file` | Write content to a file at the given path | write | CAP_FILE_WRITE | none | no | yes |
| `write_file_bytes` | Atomically replace a workspace file with bounded base64-encoded bytes | write | CAP_FILE_WRITE | none | no | no |
| `x_search` | Search posts on X | net | CAP_NET_ACCESS | none | no | no |
<!-- END GENERATED TOOL TABLE -->

## Result shapes

Tool results are JSON objects with stable field names.

| Tool | Result |
|---|---|
| `read_file` | Without paging arguments: `{content}`. With `offset`, `limit`, `line_numbers` or `max_bytes`: `{path, content, start_line, end_line, total_lines, total_bytes, truncated, line_truncated, next_offset}`. `next_offset` is the `offset` of the next page, or `null` at the end. The default page cap is 64 KiB. |
| `edit_file` | `{edited, path, replacements, diff, diff_truncated}`. `diff` is a unified diff. The edit fails if `search` is absent, or matches more than once without `replace_all: true`. |
| `apply_patch` | `{applied, dry_run, files_changed, files:[{path, action, to?, replacements?}], diff, diff_truncated}`. |
| `grep` | `{pattern, path, match_count, matches:[{path, line, text, before?, after?}], files_searched, files_skipped, truncated}`. |
| `glob` | `{pattern, path, files:[{path, modified}], total_matches, truncated}`, newest first. `modified` is seconds since the Unix epoch. |
| `web_search` | `{query, result_count, results:[{title, url, snippet}], trust}`. |
| `web_fetch` | `{url, final_url, status, content_type, format, content, bytes, total_bytes, truncated, redirects, trust}`. |
| `todo_write`, `todo_read` | `{items:[{id, text, status}], counts:{pending, in_progress, done}}`. |
| `ask_user` | `{answered: true, answer}` or `{answered: false, question, reason: "no_user_available", guidance}`. |
| `run_command` | `{exit_code, stdout, stderr, truncated, duration_ms}`. |

## Workspace search and patch

`grep`, `glob` and `apply_patch` take a required `path`: the file or directory
they work under (`"."` is the workspace root). It is the resource the gate
authorizes. Below it:

- Every file is reached through the sandbox's single-file primitives, so the
  workspace boundary and symlink rules are the same as for `read_file` and
  `write_file`. Walks never follow symlinks.
- Every file is also checked against the MAC policy (`read` for `grep`/`glob`,
  `write` for `apply_patch`). A denied file is skipped by a search and fails a
  patch.
- Walks skip `.git`, `.hg`, `.svn`, `target`, `node_modules`, `.venv` and
  `__pycache__`. There is no `.gitignore` support.
- Walks stop after 20,000 entries or 32 levels, and `grep` after reading
  64 MiB; the result then has `truncated: true`.

### `apply_patch` envelope

```json
{
  "path": ".",
  "operations": [
    {"op": "create", "path": "src/new.rs", "content": "…"},
    {"op": "update", "path": "src/lib.rs",
     "hunks": [{"search": "old text", "replace": "new text"}]},
    {"op": "move", "path": "notes.txt", "to": "docs/notes.txt"}
  ],
  "dry_run": false
}
```

- Operation paths are relative to `path`. Absolute paths and `..` are rejected.
- Each `search` must match exactly once, unless the hunk sets
  `replace_all: true`.
- The whole patch is validated in memory first, then written through
  `editing::EditTransaction`. If a write fails, the files already written are
  restored. Directories created for new files are not removed.
- **Deleting is not supported.** A tool's approval policy is fixed per tool and
  cannot depend on its arguments, so a patch cannot carry the approval that
  `delete_file` requires. A `delete` operation is rejected with a message that
  points to `delete_file`. `move` is allowed with `CAP_FILE_WRITE` because the
  content is kept.

## Web tools

`web_search` and `web_fetch` are network reads. Both need `CAP_NET_ACCESS`, and
every URL they request, including each redirect hop, must be admitted by the
agent's sandbox network allowlist, as for `http_get`. Results carry
`"trust": "untrusted_web_content"`: treat them as data, not instructions.

- `web_search` has no default provider: until one is configured the tool
  returns an error that says how to configure it. See
  [Web search providers](#web-search-providers).
- `web_fetch` converts HTML to text (`as: "text"`, the default) or Markdown
  (`"markdown"`); `"raw"` returns the body unchanged.
- In a confined sandbox (`Filesystem` or `Container` isolation) the sandbox's
  HTTP primitive returns only a status and a body. There `content_type` is
  `null` and a redirect is reported (`redirect_not_followed`) rather than
  followed. Redirect following and `content_type` are available for `Trusted`
  agents.

### Web search providers

The `[web_search]` table in `config.toml` chooses the provider:

| Key | Meaning |
|---|---|
| `provider` | `"searxng"`, `"brave"`, `"tavily"` or `"exa"`. Required. |
| `endpoint` | Endpoint override. Required for `searxng`; the others default to the provider's public API. |
| `api_key_env` | Name of the environment variable that holds the API key. Required for `brave`, `tavily` and `exa`; not accepted for `searxng`. |
| `max_results` | Upper bound on results per search, 1 to 20 (default 20). A call that gives no `max_results` gets 5, or this bound if it is lower. |
| `timeout_secs` | Timeout of one provider request, 1 to 30 seconds (default 20). |

```toml
# Self-hosted SearXNG (or any endpoint that speaks its JSON API)
[web_search]
provider = "searxng"
endpoint = "https://search.example.org/search"   # GET ?q=<query>&format=json

# Brave Search API: GET <endpoint>?q=<query>&count=<n>, header X-Subscription-Token
[web_search]
provider = "brave"
api_key_env = "BRAVE_API_KEY"
# endpoint defaults to https://api.search.brave.com/res/v1/web/search

# Tavily: POST <endpoint> {"query", "max_results", "search_depth": "basic"},
# header Authorization: Bearer <key>
[web_search]
provider = "tavily"
api_key_env = "TAVILY_API_KEY"
# endpoint defaults to https://api.tavily.com/search

# Exa: POST <endpoint> {"query", "numResults", "contents": {"text": ...}},
# header x-api-key
[web_search]
provider = "exa"
api_key_env = "EXA_API_KEY"
max_results = 10
# endpoint defaults to https://api.exa.ai/search
```

(One `[web_search]` table per file; the block above shows the four choices.)

- `web_search_url = "<url>"` still works as the older shorthand for
  `provider = "searxng"` with that endpoint; it may also be a URL template
  containing `{query}`. Setting both `web_search_url` and `[web_search]` is a
  boot error, as is any invalid value in the table.
- The API key is read from the kernel process's environment when a search is
  made. It is not stored in the database, receipts or logs, and it is removed
  from results and errors. A provider's error body is never returned: the tool
  reports the HTTP status (with a hint for 401/403 and 429).
- The endpoint's host is the only destination `web_search` contacts, and it
  must be admitted by the agent's sandbox network allowlist like any other
  URL (`allowed_network_hosts`, for example `api.search.brave.com`). Confined
  sandboxes also apply the sandbox's rules for that request: ports 80/443 only,
  the name is resolved once, every address must be public, and the connection
  is pinned to the checked addresses. Redirects are not followed, so the key is
  only ever sent to the configured host. Agents cannot add headers to any
  request; the key header comes from operator configuration only.
- Results are normalized to `{title, url, snippet}`: entries without an
  http(s) URL or with a URL over 2048 bytes are dropped, titles are cut to 300
  characters and snippets to 500, HTML markup in snippets (Brave) is removed,
  and the response body is capped at 4 MiB. Every result set carries
  `"trust": "untrusted_web_content"`.

## Images and video

The `media` toolset generates and analyses images and video. Generation tools
are offered when a provider has a key; analysis tools are always offered. A
generation result is saved to `output_path` in the workspace (written through
the agent's own `write_file_bytes`, so the gate decides it), else under
`[media.image] output_dir` / `[media.video] output_dir`, else in
`<data_dir>/media/<images|videos>/`. Every provider request, poll and download
goes through the agent's sandbox network policy.

| Tool | What it does |
|---|---|
| `image_generate` | Images from a prompt, or edits of input `images` (workspace paths or URLs). |
| `video_generate` | A video from a prompt, optionally from a first-frame `image`. |
| `video_edit`, `video_extend` | Change or continue a video given by URL (xAI; fal with an endpoint option). |
| `vision_analyze` | Ask a vision model about an image (workspace path, URL or `data:` URL). |
| `video_analyze` | Ask about a video: sent whole to a video model, else as sampled frames. |

Image providers (`[media.image] provider`, else the first with a key):
`openai` (`OPENAI_API_KEY`), `openrouter` (`OPENROUTER_API_KEY`), `xai`
(`XAI_API_KEY`), `fal` (`FAL_KEY`), `deepinfra` (`DEEPINFRA_API_KEY`), `krea`
(`KREA_API_KEY`), `meta-ai` (`META_API_KEY`) and `openai-codex` (the token file of an OpenAI sign-in).
Video providers (`[media.video] provider`, else the first with a key): `xai`,
`fal`, `openrouter`, `deepinfra` and `openai`.

```toml
[media.image]
provider = "fal"            # unset: first provider with a key
model = "fal-ai/flux-2/klein/9b"
size = "1024x1024"          # or aspect_ratio = "16:9" / "landscape"
quality = "high"
n = 1
output_dir = "images"       # workspace directory; unset: <data_dir>/media/images
download = true             # save URL results (default on)
max_download_bytes = 1073741824
poll_interval_ms = 3000     # queued jobs
timeout_secs = 600

[media.image.providers.fal]
endpoint = "https://queue.fal.run"   # API base
api_key_env = "FAL_KEY"
model = "fal-ai/flux-2/klein/9b"
token_file = "~/.codex/auth.json"     # providers that sign in with a token
options = { num_inference_steps = 4, edit_endpoint = "fal-ai/flux-2/edit" }

[media.video]
provider = "xai"
model = "grok-imagine-video"
duration_secs = 8
aspect_ratio = "16:9"
resolution = "720p"
output_dir = "videos"
download = true
max_download_bytes = 1073741824
poll_interval_ms = 3000
timeout_secs = 1800

[media.video.providers.fal]
image_model = "fal-ai/pixverse/v6/image-to-video"   # image-to-video model
options = { image_param = "image_url", edit_endpoint = "...", extend_endpoint = "..." }

[media.vision]
replay_images = 4           # newest images re-sent per request; 0 = all
max_image_bytes = 5242880   # larger images are shrunk (PNG built in) or refused
auto_shrink = true
max_source_bytes = 67108864
resize_command = ["magick", "{input}", "-resize", "50%", "{output}"]  # non-PNG shrink
resize_timeout_secs = 60
max_images_per_turn = 4     # images a user attaches to one turn; 0 = no limit
max_calls_per_image = 0     # analyses of the same image per agent; 0 = no limit
provider = "openai"         # model provider for vision_analyze; unset: auxiliary, then the agent's
max_output_tokens = 2000
prompt = "..."              # instruction to the analysing model
max_download_bytes = 52428800
download_timeout_secs = 60
video_endpoint = "https://openrouter.ai/api/v1/chat/completions"  # a model that takes video
video_model = "google/gemini-2.5-flash"
video_api_key_env = "OPENROUTER_API_KEY"
video_max_bytes = 52428800  # larger videos are sampled as frames
video_timeout_secs = 180
video_native = true         # false: always sample frames
ffmpeg_command = []         # default: ffmpeg, {input} {output} {frames} {interval}
frames = 4                  # default: the replay budget
frame_interval_secs = 2
```

Image and video results are `{provider, model, prompt, path, images|url,
media:{kind, paths}}`. A download that fails still returns the provider's URL
with `download_error`. Analysis results are `{answer, ...}`; frames are
sampled by the operator's program, run as the kernel's user without a shell.

## Todo list

`todo_write` replaces the agent's todo list; `todo_read` returns it. The list
is stored in the agent's durable KV data, so it survives a kernel restart and a
resumed session. It is one list per agent, not per conversation. The key is
reserved: `kv_put` and `kv_get` cannot touch it.

## Asking the parent and delegating

`ask_parent { question, context }` and `spawn_agent { task, role, read_only }`
are for agents that run under the orchestrator (`docs/HARNESS.md`). For a
supervised agent the turn pauses at the call and the orchestrator supplies the
result: the parent's answer, or the sub-agent's report. For any other agent
they return at once with a result saying nobody is supervising, and change
nothing. `spawn_agent` is subject to the orchestrator's depth and fan-out
limits; a refused request tells the model to do the task itself.

## Skills

`skill { name }` returns the body of an installed skill and
`skill_read { name, path, offset }` returns one of its files. Both are
read-only and return data with a provenance header; untrusted content is
wrapped in `<<<UNVERIFIED_SKILL_CONTENT` markers. They are offered only when
the agent can see an enabled skill. `skill_propose { name, description, body }`
stores a disabled, untrusted proposal and is offered only with
`[skills] offer_propose = true`. Loading a skill grants nothing and, for an
untrusted skill, narrows the rest of the turn to read-only tools plus the
tools the skill declared. See `docs/SKILLS.md`.
`skill_manage { action, name, description?, body?, old?, new? }` creates a
draft, or edits, patches or deletes a skill the same agent wrote; anything
else is refused, and an edited skill stays untrusted (see `docs/SKILLS.md`).

## Earlier conversations

`session_search { query?, conversation?, offset?, summarize? }` searches the
full text of the user's earlier conversations (the agent's tenant, never
another's), with a short summary quoted from each hit unless `summarize` is
false, and reads one of them by id. It is read-only, offered once such a conversation
exists, and its results are labelled untrusted. See `docs/MEMORY.md`.

## Loading more tools

`tool_search { names?, query? }` is the loader for everything outside the
offered list. With `names` it loads those tools; with `query` it loads the
best matches (up to 8) among the tools the agent is not offered, by name and
description; with neither it lists them and loads nothing. A tool is
loadable only when it is visible to the agent and the gate does not refuse
it statically (a missing capability, a MAC policy that denies its action for
every resource): loading never grants anything, and every call is still
decided by the gate. Loaded tools are offered from the agent's next model
call on, in later turns too, and first in the list, so a provider's
`max_offered_tools` limit keeps them. When that limit hides tools, the note
that names them tells the model to load them with `tool_search` (the old
plain-text call form is kept only when `tool_search` itself is not offered).
A turn restricted to some tools (an orchestrator step) stays restricted.
The loaded set belongs to the agent's executor: it is not persisted, so after
a restart the model loads again. The result is
`{loaded, tools:[{name, description}], not_found, note}`, or
`{loaded: [], available:[{name, description}], note}` for a listing.
`tool_search` is answered by the agent loop; called over the syscall wire it
returns an error. The delegation tools (`delegate_task`,
`delegation_status`, `complete_delegation`) and the agent messaging tools
are not in the core set either: a model that has another agent to work
with loads them with `tool_search`.

## Asking the user

`ask_user` behaves in one of two ways:

- **Headless** (the default; also `starlings -c` and the wire protocol): the
  tool returns `{answered: false, …}` telling the model to continue with its
  best assumption and state it.
- **Interactive** (`AgentKernelImpl::set_user_interactive(true)`, used by the
  `starlings` REPL): the turn pauses at the tool call. The question is emitted
  as `StreamEvent::UserQuestion { id, question, choices }`, the agent is parked
  in `Paused` with a durable checkpoint, and
  `AgentKernelImpl::pending_user_question(agent_id)` returns the question.
  `AgentKernelImpl::answer_user_question(agent_id, question_id, answer)`
  resumes the turn with the answer as the tool result.

## `run_command`

`run_command` runs a program without a shell in the native process sandbox
(bubblewrap, Linux) or the container sandbox. `timeout_secs` shortens the
30-second limit; it cannot extend it. In open security mode
([SECURITY_MODES.md](SECURITY_MODES.md)) the program runs on the host as the
user, in the working directory, with the user's environment and network; it
gets 600 seconds unless `timeout_secs` asks for up to a day, and the result's
`sandbox.backend` is `host`.

- `cwd` starts the program in a workspace subdirectory, given relative to the
  workspace (`src/app`). It must be an existing directory whose real path is
  inside the workspace: `..`, absolute paths, files and symbolic links that
  lead out are refused before anything runs. `/workspace`, where a contained
  command sees the workspace (and so where tracebacks name its files), and
  paths below it are accepted as the workspace and its subdirectories. Both
  backends support it.
- `background: true` starts the program and returns at once with
  `{process_id, background, sandbox}`. Only the native process sandbox runs
  background commands (the container backend refuses them). A background
  command gets no network, no escalation and no verification copy; at most
  4 run at once per agent, each is stopped after 30 minutes, and all of them
  are stopped when the agent's sandbox is destroyed. The last 64 KiB of each
  output stream are kept. File checkpoints cover the start of the command,
  not what it changes later.
- `process_list { process_id? }` (read-only) lists the agent's background
  commands: `{processes:[{process_id, command, args, cwd, status, exit_code,
  started_at, ended_at, stdout, stderr, output_truncated}]}`. `status` is
  `running`, `exited`, `killed`, `timed_out` or `failed`. A plain listing
  shows the last 2 KiB of each stream; with `process_id`, all that is kept.
- `process_kill { process_id }` stops one background command and every
  process it started (its process group and PID namespace), and returns
  `{process_id, status}`.

The approval `run_command` needs covers `cwd` and `background` too: an exact
grant is bound to all its arguments, and a session approval rule never covers
a call that sets either (it needs its own approval). `process_list` and `process_kill` need
no approval; a profile that may not launch commands may not use them either.
They are outside the core set: the model loads them with `tool_search`.

## Tool guards (`[tools]`)

The agent loop and the file tools carry guards that make a model's mistakes
cheaper. None of them is a security boundary: every call they see has
already passed the syscall gate.

```toml
[tools.loop_guard]
enabled = true     # watch for the same call returning the same result
warn_after = 3     # identical repeats in a turn before the result carries a warning (0: never)
stop_after = 0     # identical repeats before the turn ends (0: never)
window = 20        # how many of the turn's latest calls are compared

[tools.files]
read_dedup = true         # a repeated, unchanged read_file is answered with a short note
stale_write_guard = true  # refuse a write to a file changed on disk since the agent last read it
fuzzy_match = true        # edit_file / apply_patch match text differing only in whitespace or typographic characters
lint_builtin = true       # check JSON and TOML files after a write

[tools.files.lint]        # a check per extension, run as the agent's own run_command after a write
py = ["python3", "-m", "py_compile", "{path}"]
```

- The loop guard compares a call's tool, its arguments (key order ignored)
  and its result. A changing result counts as progress. With `stop_after`
  set, the turn ends with a summary like any other budget stop.
- Read de-duplication only shortens a read while the earlier full result is
  still in the conversation unchanged; after compaction the file is read in
  full again.
- The stale-write guard compares the file's content with what the agent last
  read or wrote. A file the agent never read, a new file and a dry run pass.
  The refusal tells the model to read the file again.
- Findings of the checks after a write are added to the tool result under
  `lint`; a check that cannot run is reported as skipped, never as a failure.

## Discord (`[integrations]`)

`discord` (fetch_messages, search_members, create_thread, send_message) and
`discord_admin` (list_guilds, server_info, list_channels, channel_info,
list_roles, member_info, list_pins, pin_message, unpin_message,
delete_message, add_role, remove_role) speak the Discord bot API with the
token in `DISCORD_BOT_TOKEN`. They are offered when the token is set.

```toml
[integrations]
discord_token_env = "DISCORD_BOT_TOKEN"   # where the bot token is
discord_api_url = "https://discord.com/api/v10"
discord_actions = []                      # empty: every action; else only these
discord_timeout_secs = 30
```

Ids are checked to be Discord snowflakes before they go into a request path;
sent messages mention no one (`allowed_mentions` is empty); the token never
appears in a result or an error. Message text comes back marked as untrusted
web content.

### Shell lines, terminals and standard input

- `shell: true` runs `command` as a shell command line (`sh -c`, or
  `[terminal] shell`); it takes no `args`.
- `pty: true` gives the command a pseudo-terminal as standard input, output
  and error (the native process sandbox and the run backends).
- `stdin: true` (with `background: true`) keeps the command's standard input
  open in the native process sandbox. `process_input { process_id, input,
  newline?, close? }` writes to a command started with `pty` or `stdin`
  (a newline is added unless `newline` is false; `close` ends its input).
- `process_wait { process_id, timeout_secs?, until_output? }` (read-only)
  waits until the command ends, or with `until_output` until it prints
  something, and returns its status with the output since the last look.
  `process_list { process_id, new_output: true }` returns only new output
  without waiting.

A call that sets `shell`, `pty` or `stdin` needs its own approval, like
`cwd` and `background`.

`[terminal]` in `config.toml`:

| Key | Default | Meaning |
|---|---|---|
| `shell` | `sh` (`cmd /C` on Windows) | Program that runs a `shell: true` line |
| `max_background_processes` | `16` | Background commands one agent runs at once (`0`: no limit) |
| `background_lifetime_secs` | `0` | Seconds before a running background command is stopped (`0`: never) |

`sudo` never prompts here: in the process sandbox it cannot raise privileges,
and on a run backend its password comes only from `[sandbox.sudo]`
(`docs/SANDBOX.md`). A failed `sudo` result carries a `note` saying what to
set.

## `execute_code`

`execute_code { code, session?, reset?, timeout_secs? }` runs a Python script
in the agent's sandbox. The script imports nothing to reach tools: `tools`
is predefined (also `import starlings_tools`), and `tools.read_file(path="a")`
or `tools.call("grep", {"pattern": "x"})` returns the tool's result; a failed
or denied call raises `tools.ToolError`. The interpreter runs as a
background command of the sandbox with an open standard input, and every
tool call it makes goes through the syscall gate as the same agent, exactly
like a call the model made. The interpreter itself is the command the gate
admitted with `execute_code`, which therefore needs the same approval as
`run_command`. Its standard input carries the tool replies.

The result is `{status, output, stderr?, error?, tool_calls, duration_ms,
session?}`: `output` is what the script printed, `error` its traceback.
With `session`, the interpreter stays alive and keeps its variables and
imports for the next call with the same name; `reset: true` starts it again.
Sandboxes without background commands with standard input run the script
once in the foreground and tool calls raise `ToolError`.

`[code_execution]` in `config.toml`:

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Offer `execute_code` |
| `interpreter` | `python3` | Interpreter run in the sandbox |
| `timeout_secs` | `900` | Longest one call runs when it gives none (`0`: no limit) |
| `allowed_tools` | `[]` (all) | Tools a script may call |
| `max_tool_calls` | `0` (no limit) | Tool calls one script makes |
| `max_output_bytes` | `0` (all) | Output returned to the model, start and end kept |

## The app window (`desktop_ui`)

These tools act on the desktop app or web dashboard window that shows the
conversation. They are offered only while such a window is running the
conversation's turn (a terminal chat, the messaging gateway and scheduled
jobs never see them), and each call still goes through the syscall gate.
The `desktop_ui` toolset holds all of them.

| Tool | What it does | Declared as |
|---|---|---|
| `read_terminal` | Reads a terminal pane. Terminals mirror the commands the agent ran in this window; `start_line` and `count` page through one | read |
| `close_terminal` | Closes a terminal pane | write |
| `desktop_preview` | Opens a page served on this computer (`http://localhost:PORT/...`) or an `.html`, `.htm` or `.svg` file of the workspace in the preview pane, closes it, or reads its text. The file is read through the gate as the agent, at most 8 MiB | write |
| `drive_preview` | Lists a file preview's links, buttons and fields as refs, then clicks, hovers, types, presses keys, scrolls, goes back or reloads; each action answers with the elements that changed | write |
| `annotate_preview` | Draws a labelled outline on an element of a file preview, removes one, or clears them | write |
| `read_window_below` | Names the application window behind the Starlings window (app, title, bounds); nothing is captured. Desktop app on macOS and Linux (X11, needs `xprop`) | read |
| `focus_pane` | Brings forward the message box, the conversation list, or the memory, skills, MCP, terminal or preview panel | write |
| `react_to_message` | Puts an emoji reaction on one of the user's messages | write |
| `gui_tour` | Lists the parts of the window it can point at, shows one step, runs a tour (its own steps or the built-in one) and moves through it | write |
| `show_tip` | Shows a one-sentence tip bubble, pointing at a part of the window or centred | write |
| `set_theme` | Changes the colour mode (light, dark, system), the accent colour and the density; kept for that window | write |
| `desktop_project` | Lists the project folder of new conversations and the recent conversations; `open` makes a folder (relative to the workspace, or absolute) the project of new conversations and opens a new conversation there when the turn ends: it needs an approval of the exact call in guarded mode, where a workspace folder must also pass the gate's path check and the file-system root and the home folder are refused; in open mode any folder opens, approved by the mode and recorded in the receipt, and the window says the project folder changed; `switch` opens another conversation when the turn ends | write |

None needs an approval by default. The preview frame of a file runs
without the window's origin, so a page can reach nothing outside its frame;
served pages are shown, not driven (use the browser tools for those). Text
read from a terminal, a page or another window is marked untrusted.

`[desktop_ui]` in `config.toml`:

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Offer the `desktop_ui` tools in turns a desktop or web window runs; `false` hides them and refuses calls |
