# Computer control: browser and desktop

Starlings lets an agent drive a real browser through the DevTools protocol,
and applications on a Linux desktop through the accessibility bus. This page
says what is built, how each call is governed, and what is not covered.

Governance is on **named elements and actions, not pixels**. The layers, in
the order an agent should reach for them:

1. Structured tools (files, HTTP, commands): no user interface at all.
2. The browser's accessibility tree (`browser_*`).
3. The desktop accessibility tree (`ui_apps` … `ui_act`).
4. Vision grounding (`ui_locate`): a model proposes positions in a
   screenshot; the kernel resolves each to a named element where it can.
5. Raw input (`ui_click_at`, `ui_type_text`, `ui_key`): last, off by default.

The first half of this page is the browser; [Desktop control](#desktop-control)
is the second.

**What has been exercised.** The kernel side of both is tested against
in-process fake drivers. The DevTools driver is tested against a real
headless Chromium serving local `wiremock` pages. The desktop helper and its
AT-SPI backend are tested against a real accessibility bus in an isolated
Xvfb session with a small GTK 3 application (see [Tests and CI](#tests-and-ci)
for exactly what that covers). One live-model pass over both, against a local
mock site and an isolated X11 session, is recorded in
[LIVE_ACCEPTANCE.md](LIVE_ACCEPTANCE.md), including what did not work
(`ui_locate`). No public website has been visited, and no test has touched a real user's desktop
session, a Wayland compositor, macOS or Windows.

## Layers

| Layer | Where | What it does |
|---|---|---|
| Tools | `ToolRegistry::register_browser_tools` | Ten `browser_*` tools with validated security declarations. Not in the core tool set; offered to a model only while the browser is available. |
| Gate | `ToolRegistry::authorize_and_acquire_call` | Declaration, namespace, capability, MAC (`browser` action), approval, cgroup slot: the same path as every other tool. |
| Subsystem | `kernel::browser` (`BrowserManager`, `BrowserResourceProvider`) | One browser per agent, refs, action classifier, domain policy, audit. Linux analogue: a device class with a pluggable low-level driver. |
| Driver | `resources::cdp::ChromiumDriver` (cargo feature `browser`) | Starts Chromium and speaks DevTools. All protocol code is here; the kernel has none. |

## Turning it on

The browser is off unless all of these hold. Otherwise every browser tool
returns `browser unavailable: <reason>` and none is offered to models.

1. The binary is built with the driver: `cargo build -p starlings-cli --features browser`.
   The default build does not compile it.
2. `[browser] enabled = true` in the configuration.
3. A Chromium or Chrome executable is named by `[browser] executable` or the
   `STARLINGS_BROWSER_EXECUTABLE` environment variable, and exists. Starlings
   never downloads a browser by itself; `starlings acp --setup-browser` finds
   one, or installs Chromium with the system package manager when you agree,
   and writes these settings (docs/ACP.md).
4. The MAC policy allows the `browser` action for the agent's profile. The
   default policy has no such rule, so add one per profile (see
   [POLICY.md](POLICY.md)); `kernel::browser::mac_allow_rules` builds the same
   rules in code:

   ```toml
   [[rule]]
   subject  = "profile:standard"
   action   = "browser"
   object   = "*"
   decision = "allow"
   ```

```toml
[browser]
enabled = true
executable = "/usr/bin/chromium"
allowed_hosts = ["docs.example.com", "*.example.org"]
denied_hosts = ["ads.example.org"]
allowed_ports = []          # empty means 80 and 443
idle_timeout_secs = 300
no_sandbox = false          # only where Chromium cannot create its own sandbox
```

### Backends

`[browser] backend` picks where the page runs. Every backend is driven by the
same tools; only `local` and `lightpanda` (started with `engine_proxy = true`)
send all their traffic through the kernel's egress proxy. For the others the
domain policy applies to the URLs the tools open and land on.

| `backend` | What it is | Needs |
|---|---|---|
| `local` (default) | A private headless Chromium with a throwaway profile | `executable` |
| `attach` | The user's own running browser: its tabs, profile and sign-ins. The kernel works in a tab of its own and closes only that tab | `cdp_url` (`http://127.0.0.1:9222` or a `ws://` address), or `attach_launch = true` with `executable` (started on `attach_port`, on `profile_dir` when set) |
| `browserbase` | A Browserbase cloud session, released when the session closes | `BROWSERBASE_API_KEY` (or `api_key_env`), `project_id` or `BROWSERBASE_PROJECT_ID` |
| `browser_use` | A Browser Use cloud browser, stopped when the session closes | `BROWSER_USE_API_KEY` (or `api_key_env`) |
| `firecrawl` | A Firecrawl cloud browser session, deleted when the session closes | `FIRECRAWL_API_KEY` (or `api_key_env`) |
| `lightpanda` | The Lightpanda engine (`lightpanda serve`), started per session | `executable`, or `endpoint` of a running engine; `engine_args` |
| `camofox` | A Camofox server (Camoufox, an anti-detection Firefox) driven over its REST API; each session gets its own user id, deleted with its cookies when the session closes | `endpoint` (default `http://127.0.0.1:9377`), `endpoint_key_env` naming the variable with its API key (default `CAMOFOX_API_KEY`) when the server wants one; a build with the `browser` feature |

`api_url`, `session_timeout_secs` and `session_options` (extra fields of the
session request, for example `{ proxies = true }`) tune the cloud backends.

With `camofox`, the server's snapshot gives element refs but no DOM facts.
The facts the classifier needs are read from the page by matching each
element's role, accessible name and position among equal elements; an
element that cannot be matched unambiguously gets no ref. Because the
server acts on its own ref rather than on the element the facts came from,
every `click`, `type` and `press` on a Camofox element is classified
`unknown` and needs an exact approval. Not available with Camofox:
`browser_select`, element screenshots (`browser_screenshot` with `ref`),
`browser_cdp`, `browser_dialog`, `browser_vault` fill, `browser_press` with a
`ref` for keys other than Enter and Space on a control, and the `frame`
argument; elements inside iframes are not listed. These answer "this
browser backend does not support the operation".

To attach to your own Chrome, start it with remote debugging and point the
kernel at it:

```sh
google-chrome --remote-debugging-port=9222 --user-data-dir="$HOME/.config/chrome-agent"
```

```toml
[browser]
enabled = true
backend = "attach"
cdp_url = "http://127.0.0.1:9222"
```

### Scripts, DevTools commands, dialogs and saved logins

- `browser_exec` runs JavaScript in the page and `browser_cdp` sends one raw
  DevTools command. `script_approval = "none"` (default) runs them without a
  prompt; `"user"` asks for an exact approval of each script (bound to its
  digest) and of each DevTools command whose name does not start with `get`,
  `describe`, `query`, `capture` or `search`. `script_timeout_secs` (default
  20, at most 25) and `script_max_result_bytes` (default 64 KiB) bound them.
  `Page.navigate` through `browser_cdp` is checked against the domain policy,
  and a page that ends up on a denied host is closed.
- While a JavaScript dialog is open the page is paused: results report it as
  `dialog`, and every tool but `browser_dialog`, `browser_cdp` and
  `browser_vault` refuses with the dialog's text until it is answered.
- `browser_vault` uses logins saved in the kernel's credential store (the same
  store as MCP keys: the operating system's store, or owner-only files). A
  login is filled only into a page on its own host or a subdomain of it, and
  its password never appears in a result, error, log or the conversation.
  `vault_approval = "user"` asks before each fill (default `"none"`). Save
  logins with `starlings browser vault add NAME --host HOST --user USER`
  (the password is read from standard input).

Capabilities: the reading tools need `CAP_NET_ACCESS`; the tools that act on a
page (`click`, `type`, `select`, `press`, `dialog`, `cdp`, `exec`, `vault`) also need `CAP_EXEC`, so a
`read-only` profile can look but not act.

## Isolation

- **One browser per agent.** It starts on the first browser call, is closed
  when the agent or its sandbox is destroyed, and is closed after
  `idle_timeout_secs` without a call. Closing kills the process and deletes
  the profile.
- **Private profile.** Each session gets an empty profile directory under the
  system temporary directory
  (`starlings-browser/<store>/<agent>/<session>/profile`). It is
  deliberately outside the agent's workspace, so cookies and stored logins
  cannot be read back with the file tools. Nothing is shared between agents
  or between sessions of one agent.
- **Crash recovery.** `<store>` is the kernel's own directory name, the same
  one its managed workspaces use: the store identity for a persistent
  database, `instance-<uuid>` for an in-memory kernel. A crash skips the
  orderly close, so when the same store starts again
  (`rehydrate_agents`) the kernel kills every process whose command line
  names a profile under its own directory, with their descendants, and
  removes those profiles. Browsers of another store or another in-memory
  kernel are never touched, nor are this kernel's live sessions.
- **Downloads are refused** by the driver. There is no upload tool.
- **A cancelled call closes the session.** The operation runs to its end in
  its own task, so a browser that is starting is never orphaned; the session
  is then closed and its profile removed.
- **Chromium's own sandbox stays on** unless `no_sandbox = true`.

## Domain policy

`allowed_hosts`, `denied_hosts` and `allowed_ports` have the semantics of the
sandbox `EgressPolicy`: exact hosts or `*.suffix`, deny wins, an empty allow
list allows nothing, and addresses that resolve to private or loopback ranges
are refused unless the literal address is allowed.

The policy is enforced by a proxy, not by trusting the page:

- For each session the kernel binds a loopback egress proxy that applies the
  policy to every connection.
- Chromium is started with that proxy for all schemes, with loopback not
  bypassed, with its own host resolution disabled (so a name can only be
  reached through the proxy), with QUIC off and with non-proxied WebRTC UDP
  off.
- So top-level navigations, redirects, images, scripts, frames, `fetch`, and
  WebSockets all meet the same policy. Refused requests are reported to the
  model as `blocked_requests` in the next navigate or snapshot result.
- `browser_navigate` also checks the URL before it starts (http and https
  only) and checks the final URL after redirects.

## Tools

Every result is a JSON object that starts with `action_class` and, where it
carries page content, has `"trust": "untrusted_web_content"`.

| Tool | Arguments | Read-only | Result |
|---|---|---|---|
| `browser_navigate` | `url` | yes | `url`, `title`, `blocked_requests` |
| `browser_back` | | yes | as navigate |
| `browser_snapshot` | | yes | `outline`, `node_count`, `truncated`, `frames`, `blocked_requests` |
| `browser_read` | `ref?`, `frame?` | yes | `text` (at most 16 KiB of characters), `truncated` |
| `browser_wait` | `text?`, `ref?`, `ms?`, `timeout_ms?` | yes | `found`, `waited_ms` (at most 15 s) |
| `browser_screenshot` | `ref?` | yes | `path` (`browser-screenshots/screenshot-NNNN.png` in the workspace), `bytes`, `sha256` |
| `browser_click` | `ref` | no | `action_class`, `rule`, `approval`, `element` |
| `browser_type` | `ref`, `text`, `submit?` | no | as click |
| `browser_select` | `ref`, `value` | no | as click |
| `browser_press` | `key`, `ref?` | no | as click |
| `browser_dialog` | `action` (`accept`/`dismiss`), `prompt_text?` | no | `handled` (the dialog's kind and text), `accepted` |
| `browser_cdp` | `method`, `params?`, `frame?` | no | `method`, `result` (or `result_text` cut to `script_max_result_bytes`), `url`, `frame` |
| `browser_exec` | `script`, `frame?` | no | `result` (the JSON value the script returns), `url`, `frame` |
| `browser_vault` | `action` (`list`/`fill`), `name?`, `submit?` | no | `logins` (names, hosts, user names), or `username_filled`, `password_filled`, `submitted` |

Not shipped: tabs (`browser_tabs`, `browser_close_tab`), upload and download
tools. A page that opens a new tab or window is not followed.

"Read-only" means the tool does not change page state beyond a GET; the
executor may run read-only calls of one turn side by side.

### Snapshot and refs

`browser_snapshot` returns the accessibility tree of the page and its
iframes as an indented outline, one line per meaningful node:

```text
- heading "Search results"
  - link "First result" [ref=e7] (-> docs.example.com)
  - textbox "Query" [ref=e8] value="rust" focused
```

- At most 400 lines and 24 KiB; names are cut at 120 characters. `truncated`
  says when a limit was hit.
- A ref is valid for the document it was issued for and only if it is in the
  latest snapshot. After a navigation, or if the element is gone, the tool
  answers that the ref is stale and asks for a new snapshot.
- Quotes in page text are replaced, so page text cannot forge a `[ref=…]`
  marker outside the quoted name.
- Elements are addressed by ref only. There are no coordinate arguments.

### Frames

Elements inside iframes, same-origin or cross-origin, are part of the
snapshot. Each frame's content starts with a line such as
`- frame "f2 pay.example"`, and its elements get refs like any other, so
`click`, `type`, `select`, `press`, `read` and `screenshot` act on them.
`frames` in the snapshot result lists every iframe: its ref (`f1`, `f2`, …),
its parent frame, its host, its URL and `status` (`ok` or `refused` with a
`reason`).

- The domain policy applies to each frame's own host and to every frame
  above it. A frame from a denied host (or inside one) is listed with its
  host only: its URL and content are not shown, and nothing in it can be
  read, scripted or driven. A frame on `about:blank`, `about:srcdoc`,
  `data:` or `blob:` takes its parent's host.
- `browser_read`, `browser_exec` and `browser_cdp` take an optional `frame`
  (a frame ref from the latest snapshot) to work in that frame. A script in
  a frame runs in an isolated world: it sees the frame's DOM, not the
  variables of the frame's own scripts. `browser_cdp` with `frame` goes to
  the session that holds the frame (the page's own for a same-process
  frame). Like element refs, frame refs are void after a `browser_exec` or
  `browser_cdp` call (the page may have changed): take a new snapshot.
- The approval context of an element in a frame carries `frame_host`, and
  the frame's ref and host are part of the context of a frame-scoped
  `browser_exec` or `browser_cdp`, so a grant is bound to that frame.
- Before acting, the frame is checked again on the live page: if it is gone
  or now on another host, or that host is denied, the call is refused.
- Cross-process (site-isolated) frames are reached over a second DevTools
  connection to the browser. Where that connection cannot be made (a
  `wss://` cloud address), those frames are not listed. At most 32 frames
  are read per page.

## Consequential actions

Each `click`, `type`, `select` and `press` is classified from the element and
its form, not from the tool name:

`read` < `input` < `navigate` < `submit` < `send` < `download` < `upload` <
`secret_entry` < `account_change` < `delete` < `pay` < `file_dialog_write` <
`system_settings` < `install` < `terminal_input` < `unknown`

The last four before `unknown` are assigned only by the desktop classifier
(see [Desktop action classes](#desktop-action-classes)).

`read`, `input`, `navigate` and `submit` (a GET form, such as a search box)
run without approval. Every other class is consequential. An element the
kernel cannot describe is `unknown`, which is consequential.

How approval works:

1. Before the gate runs, the kernel resolves the ref against the latest
   snapshot, builds an *action context* (element role and name, page host,
   input type, form action host and method, link host) and classifies it.
   Anything the caller put in the `action_context` argument is overwritten.
2. If the class is consequential, the call needs a user approval. The approval
   digest covers the tool arguments and the action context, so a grant is
   bound to that element on that page host. It is single use.
3. Just before acting, the provider reads the element again from the live
   page. If its role, name, host or class differs from what was approved, the
   call is refused and nothing is clicked.
4. Approvals come only from `approve_tool_call` on the kernel API.
   `AgentKernelImpl::browser_action_preview` gives a UI the class, rule and
   element to show the user. Page text is data: nothing a page says can
   approve, pre-approve or reclassify an action.

The class is in the tool result (`action_class`), in the audit log
(`browser_action`, `starlings.browser.action_class=<class>`), on the tool span
as the attribute `starlings.browser.action_class`, and in the run receipt.

Typing into a password, one-time-code or card field is `secret_entry`: it
needs approval, and the text is replaced by `[redacted sha256:…]` in the
execution stream and audit trail. The text is still in the model's own tool
call in the conversation history.

### Rules

The highest class among the matching rules wins. This table is generated from
`kernel::browser::action::ACTION_RULES` and checked by a test.

<!-- BEGIN GENERATED ACTION RULES -->
| Rule | Class | Applies to | Matches |
|---|---|---|---|
| `secret.input-type-password` | `secret_entry` | type/select, type+submit | type: password |
| `secret.autocomplete` | `secret_entry` | type/select, type+submit | autocomplete: current-password, new-password, one-time-code, cc-number, cc-csc, cc-exp, cc-exp-month, cc-exp-year, cc-name |
| `upload.input-type-file` | `upload` | click/Enter, type/select, type+submit, key | type: file |
| `download.link-attribute` | `download` | click/Enter, type+submit | link with `download` |
| `pay.form-with-card-field` | `pay` | click/Enter, type+submit | submits a form with a card field |
| `send.non-get-form` | `send` | click/Enter, type+submit | submits a non-GET form |
| `submit.get-form` | `submit` | click/Enter, type+submit | submits a GET form |
| `navigate.link` | `navigate` | click/Enter | link |
| `secret.field-name` | `secret_entry` | type/select, type+submit | name: password, passwd, passphrase, passcode, pin, card number, cardnumber, credit card, debit card, cvv, cvc, csc, security code, ssn, social security, api key, apikey, api token, access token, secret, private key, recovery code, verification code, otp, iban, routing number, account number, passwort, kennwort, contraseña, contrasena, mot de passe, senha |
| `pay.keyword` | `pay` | click/Enter, type+submit | name: pay, payment, buy, purchase, checkout, check out, place order, order now, complete order, confirm order, submit order, subscribe, donate, add funds, top up, upgrade plan, transfer money, send money, pagar, comprar, payer, acheter, kaufen, bezahlen, zahlungspflichtig |
| `delete.keyword` | `delete` | click/Enter, type+submit | name: delete, remove, erase, destroy, purge, discard, trash, wipe, terminate, unsubscribe, deactivate, clear all, close account, cancel subscription, cancel membership, cancel plan, cancel order, cancel booking, cancel reservation, eliminar, borrar, supprimer, löschen, loeschen, entfernen, excluir |
| `account.keyword` | `account_change` | click/Enter, type+submit | name: password, change email, update email, change phone, two factor, two step, 2fa, mfa, authenticator, permissions, permission, make admin, grant access, revoke, transfer ownership, sign out of all, log out of all, sign out everywhere, log out everywhere, reset account, generate api key, create api key, regenerate, authorize, authorise |
| `send.keyword` | `send` | click/Enter, type+submit | not a GET form submission; name: send, post, publish, comment, reply, share, tweet, submit, sign up, register, apply, confirm, invite, enviar, publicar, envoyer, publier, senden, absenden |
| `download.keyword` | `download` | click/Enter, type+submit | name: download, export, herunterladen, descargar, télécharger |
| `upload.keyword` | `upload` | click/Enter, type+submit | name: upload, attach file, choose file, browse files |
<!-- END GENERATED ACTION RULES -->

## Limits

- Keyword rules are heuristics. They cover English and a few German, Spanish,
  French and Portuguese words. A button whose label says nothing about what
  it does ("OK", an icon with no name) and that is not in a non-GET form is
  classified `input`. Structural rules (non-GET form submission, password and
  card fields, download links) do not depend on wording.
- A script on the page can do anything on any click. The classifier sees the
  element and its form, not the handlers attached to it. The domain policy
  still bounds where data can go.
- Keys and typed text go to the focused element of the page, which in a
  frame is the element the tool focused first.
- Clicks are dispatched to the element through the DOM, not as pointer events
  at coordinates. Pages that need real pointer movement or drag will not work.
- No tabs, uploads, downloads, dialog handling, or file choosers.
- The browser's network stack does its own TLS; the proxy sees host and port,
  not HTTPS paths.

## Desktop control

Desktop control drives applications through the platform accessibility API.
The Linux analogue is the input subsystem with seat management: one *seat*
(the desktop), held by one agent at a time, with a kill switch.

| Layer | Where | What it does |
|---|---|---|
| Tools | `ToolRegistry::register_desktop_tools` | Ten `ui_*` tools with validated security declarations. Not in the core tool set. |
| Gate | `ToolRegistry::authorize_and_acquire_call` | The same path as every other tool. Action label `desktop`, resource `desktop:seat`, capability `CAP_EXEC` (`ui_locate` also `CAP_NET_ACCESS`). |
| Subsystem | `kernel::desktop` (`DesktopManager`, `DesktopResourceProvider`) | The seat, per-agent trees and refs, application policy, action classifier, rate and duration limits, kill switch, audit. |
| Helper | `starlings-desktop-helper` (`resources`, cargo feature `desktop`) | A separate process: the only one that connects to the accessibility bus or synthesises input. The kernel speaks `kernel::desktop::protocol` to it. |

`ResourceType::Desktop` is its own resource type with its own action,
`SecurityAction::DesktopAutomation`. `Peripheral` was not reused: its tools
carry a mandatory per-tool approval, activity leases and a
read/write/credential action set, none of which fit read-only tree reads or
approval decided per call from the element.

### Platform status

| Platform | Backend | Status |
|---|---|---|
| Linux, X11 | AT-SPI2 over D-Bus (`atspi` crate); X11 for screenshots, window activation and key chords | Implemented. Exercised in an isolated Xvfb session only. |
| Linux, Wayland | AT-SPI2 for trees and element actions | The element layer uses the same code and has not been run under a Wayland compositor. Screenshots, `ui_focus` and raw input need an X server; for native Wayland windows they do not work. See [Raw input](#raw-input-and-its-limits). |
| macOS | `AXUIElement` | Not implemented. The helper answers "not implemented on this platform" (tracked in #484). |
| Windows | UI Automation | Not implemented. Same answer (tracked in #484). |

### Turning it on

The desktop is off unless all of these hold. Otherwise every `ui_*` tool
returns `desktop unavailable: <reason>` and none is offered to models.

1. The CLI is built with the launcher and the helper is built:
   `cargo build -p starlings-cli --features desktop` and
   `cargo build -p starlings-resources --features desktop`. The helper is
   found through `[desktop] helper`, then `STARLINGS_DESKTOP_HELPER`, then
   next to the running executable.
2. `[desktop] enabled = true`.
3. `[desktop] allowed_apps` names the applications. It is empty by default,
   and empty means nothing can be controlled.
4. A MAC rule allows the `desktop` action for the agent's profile
   (`kernel::desktop::mac_allow_rules`, or the same line in a policy file).
   The default policy has none.
5. The run has an interactive approver, or `session = "isolated"`.
6. The kill switch is not latched.

```toml
[desktop]
enabled = true
allowed_apps = ["gedit", "org.gnome.Calculator"]   # whole application names
denied_apps = []                 # wins over allowed_apps
session = "current"              # or "isolated"
raw_input = false                # ui_click_at, ui_type_text, ui_key
allow_unresolved_in = []         # apps where a click on no named element needs no approval
max_actions_per_minute = 30
max_run_secs = 900
# helper = "/usr/libexec/starlings-desktop-helper"

[desktop.grounding]              # ui_locate; omit to leave it unavailable
provider = "grounder"
model = "ui-vision"
base_url = "http://127.0.0.1:8000/v1"
# coordinate_format = "auto"     # or "normalized_1000", "normalized_1", "pixels"

# Conventions by model id, checked before the shipped table; "auto" turns a
# shipped hint off for a model (it is then calibrated).
# [[desktop.grounding.coordinate_hints]]
# model = "my-grounder-*"
# coordinate_format = "normalized_1000"
```

### Tools

| Tool | Read-only | What it does |
|---|---|---|
| `ui_apps` | yes | Windows of the allowed applications (window id, application, title, role, size, focus). Applications that may not be controlled are named with the reason; their window titles are not shown. |
| `ui_tree {window, depth?}` | yes | The window's accessibility tree as an outline, one line per element with a ref (`[ref=u12]`). At most 400 elements, depth 12, 24 KiB. |
| `ui_read {ref}` | yes | Text of one element, at most 16 Ki characters. Never a password field. |
| `ui_screenshot {window \| ref}` | yes | A PNG into `desktop-screenshots/` in the workspace, plus an image reference (see [Images](#images-on-messages)). |
| `ui_locate {window, instruction}` | yes | Vision grounding. Needs `[desktop.grounding]`. |
| `ui_act {ref, action, value?}` | no | `press`, `set_value`, `select`, `focus`, `expand` or `scroll` on a named element. |
| `ui_focus {window}` | no | Raise a window and give it keyboard focus. |
| `ui_click_at {window, x, y}` | no | Raw: click at window-relative pixels. |
| `ui_type_text {window, text}` | no | Raw: type into whatever has focus in the focused window. |
| `ui_key {window, keys}` | no | Raw: one key or chord, such as `Enter` or `Ctrl+S`. |

Refs work as in the browser: stable while the element exists, valid only for
the latest tree of their window. A stale ref fails with a message that says
to re-read the tree. Every result carries
`"trust": "untrusted_screen_content"`, and a turn that read the screen is
tainted for memory writes exactly as a turn that read the web.

### The helper and the kill switch

The kernel starts at most one helper. It passes a random per-launch token in
the helper's environment and talks to it over the helper's standard input and
output: 4-byte big-endian length, then JSON. The first frame must carry
protocol version 1 and the token; a wrong version or token is refused and the
helper exits. The helper takes no arguments and listens on nothing.

`AgentKernelImpl::desktop_stop(reason)` is the kill switch:

- every desktop call in flight fails with "stopped", whatever the helper was
  doing;
- the helper's process group is killed with `SIGKILL` (in an isolated
  session, the private bus and display too);
- every later desktop call fails closed, and the tools are no longer offered,
  until an operator calls `desktop_resume()`.

It runs on kernel shutdown. Killing or removing an agent ends only that
agent's desktop session and frees the seat. In the CLI the operator commands
are `/desktop stop` and `/desktop resume`. There is no wire syscall and no
`starlingsctl` subcommand for either: `starlingsctl` talks to a server over
the wire protocol, which this change does not touch. Nothing an agent can
call resumes.

### Applications that may be controlled

`allowed_apps` and `denied_apps` match the whole application name as the
accessibility bus reports it, case-insensitively. Deny wins. Three things are
denied whatever the lists say:

- password managers and credential stores, authentication agents, and
  Starlings itself (`kernel::desktop::action::ALWAYS_DENIED_APPS`);
- any window whose title is an authentication or keyring prompt
  (`ALWAYS_DENIED_WINDOW_TITLES`: "Authentication Required", "Unlock
  Keyring", polkit, `sudo`, …);
- any dialog that contains a password field.

The check runs when windows are listed, again when a tree is read, and again
on the live window before every action. A screenshot or a raw click is
refused when such a window overlaps the target area. These lists are names
and titles: an application that prompts for a credential in an ordinary
window with an ordinary title is not recognised.

### Desktop action classes

Each `ui_act`, `ui_focus` and raw-input call is classified by the kernel from
what the helper reports: application, window title and role, element role and
name, and whether the element holds a plain or a protected value. Nothing in
the model's arguments takes part; an `action_context` argument is
overwritten. The classes are the browser's plus four:

| Class | Assigned when |
|---|---|
| `file_dialog_write` | saving, replacing or deleting through a file chooser |
| `system_settings` | any change in a system-settings application, or a control named like a system setting |
| `install` | any change in a software installer, or a control named install/update/uninstall |
| `terminal_input` | text or keys sent to a terminal (element role `terminal`, or a terminal application) |

Approval works as in the browser. The digest covers the tool arguments and
the context, so a grant is bound to that application, window title, element
role and element name, and is single use. Immediately before acting the
kernel reads the window and the element again; if anything in the context
differs, nothing is done. Text on the screen is data and cannot approve
anything. Anything the classifier cannot describe needs approval.

Text entered under a consequential class (a password, a shell command) is
shown to observers as `[redacted sha256:…]`. Every action is written to the
audit log as `desktop_action` with
`starlings.desktop.action_class=<class>`, `app`, `window`, `role`, `name`,
`approval` and `decision`; the kill switch as `desktop_stop`; a grounding
call as `desktop_grounding`. Desktop calls are in the run receipt like any
tool call.

This table is generated from `kernel::desktop::action::DESKTOP_ACTION_RULES`
and checked by a test. Keyword lists marked as shared are the browser's.

<!-- BEGIN GENERATED DESKTOP ACTION RULES -->
| Rule | Class | Applies to | Matches |
|---|---|---|---|
| `desktop.secret.protected-field` | `secret_entry` | set value, type text | password or protected field |
| `desktop.terminal.input` | `terminal_input` | set value, type text, key, press/click | element role `terminal`, or a terminal application |
| `desktop.settings.app` | `system_settings` | press/click, select, set value, type text, key | a system-settings application |
| `desktop.install.app` | `install` | press/click, select, set value, type text, key | a software installer |
| `desktop.file-dialog.write` | `file_dialog_write` | press/click, select | in a file-chooser window; name: save, save as, replace, overwrite, export, create, ok, speichern, ersetzen, guardar, reemplazar, enregistrer, remplacer, salvar |
| `desktop.raw.unresolved` | `unknown` | press/click, type text, key | not resolved to a named element, application not on `allow_unresolved_in` |
| `desktop.raw.key-chord` | `unknown` | key | chord with Ctrl, Alt or Super |
| `desktop.raw.text-submits` | `send` | type text | text contains a line break |
| `desktop.secret.field-name` | `secret_entry` | set value, type text | name: keywords of browser rule `secret.field-name` |
| `desktop.pay.keyword` | `pay` | press/click, select | name: keywords of browser rule `pay.keyword` |
| `desktop.delete.keyword` | `delete` | press/click, select | name: keywords of browser rule `delete.keyword` |
| `desktop.delete.own-keyword` | `delete` | press/click, select | name: empty trash, empty wastebasket, move to trash, move to wastebasket, format, factory reset, erase disk, shred |
| `desktop.account.keyword` | `account_change` | press/click, select | name: keywords of browser rule `account.keyword` |
| `desktop.send.keyword` | `send` | press/click, select | name: keywords of browser rule `send.keyword` |
| `desktop.install.keyword` | `install` | press/click, select | name: install, uninstall, update all, upgrade, apply updates, restart and install, installieren, instalar, installer |
| `desktop.settings.keyword` | `system_settings` | press/click, select | name: shut down, shutdown, power off, restart, reboot, log out, sign out, suspend, hibernate, disable firewall, turn off firewall, allow remote, enable sharing |
<!-- END GENERATED DESKTOP ACTION RULES -->

### Vision fallback

`ui_locate` is for what the accessibility tree does not show. The kernel
takes a screenshot of the window, sends it with the instruction to the
provider named in `[desktop.grounding]`, and expects one JSON object with
candidate boxes. A reply that is not that JSON is an error.

- Coordinates: vision models disagree on units (pixels of the image, a
  0–1000 grid, 0–1 fractions). The request states the image size and asks
  for one convention. A fixed `[desktop.grounding] coordinate_format` is
  used as given. With `"auto"` (the default) the convention is chosen per
  grounding model, in this order:
  1. **Hints**: the first entry of `[[desktop.grounding.coordinate_hints]]`
     and then of the shipped table (`crates/kernel/data/grounding_hints.toml`)
     whose `model` pattern matches the model id. The table is data, not
     code; it lists only conventions seen in live runs (Qwen3-VL:
     `normalized_1000`; Claude models: `pixels`).
  2. **Calibration**: for a model no hint covers, one extra request, once
     per model and process: a 640 x 400 reference image with one black
     square (160,60 80x80), asked with the ordinary prompt. The square is
     placed so that pixel and 0–1000 grid values both fit the image but
     point at different places; whichever single convention puts the
     answer's centre within 40 px of the square's centre is used. The
     reply's stated units are not trusted, since models label grid values
     "pixels". The call is charged and audited like any grounding call
     (`calibration=<format> (calibrated)`).
  3. **Values**: if calibration is inconclusive, replies are read as
     before: stated units win, otherwise fractions within 0–1 are read as
     `normalized_1`, integers that overrun the image but fit 0–1000 as
     `normalized_1000`, and integers that fit the image as pixels (logged
     as *assumed* when they would also fit the 0–1000 grid).
  Conversion happens in one place
  (`kernel::desktop::grounding::to_pixels`); values that fit no convention,
  negative values, and replies whose every box lies outside the image are
  errors. The convention applied and how it was chosen (`configured`,
  `hint`, `calibrated`, `stated`, `detected`, `assumed`) are recorded in the
  audit entry.

- The request goes through the kernel connector as any model call: it is
  charged to the agent's cgroup token quota, rate limited
  (`[desktop.grounding] max_calls_per_minute`, default 10), and audited.
  `ui_locate` needs `CAP_NET_ACCESS` in addition to `CAP_EXEC`.
- The grounding model is separate from the agent's own model. Any
  OpenAI-compatible endpoint works, including a local server; set
  `STARLINGS_DESKTOP_GROUNDING_API_KEY` if it needs a key.
- Each candidate's centre is resolved to the deepest named element of the
  latest tree that contains it. A resolved candidate comes back with its
  `ref`, role and name, and the agent should use `ui_act` with that ref.
- One adapter serves a local and a hosted model: the kernel trait is
  `kernel::desktop::Grounder`, and its implementation `ModelGrounder` sends
  an OpenAI-shaped request through the connector, so a local server (vLLM,
  llama.cpp) and a hosted vision model behind an OpenAI-compatible endpoint
  are both just a `[desktop.grounding]` provider. #485 names no particular
  hosted computer-use API, so none is implemented. A vendor tool that
  answers with actions instead of boxes would be another `Grounder`,
  installed with `install_desktop_grounder`, and its answer would still have
  to come back as candidate boxes that the kernel resolves and governs.
- The grounding call quota (`max_calls_per_minute`, across all agents) is
  counted apart from the desktop action limit (`max_actions_per_minute`):
  running out of one leaves the other untouched
  (`vision_grounding_has_its_own_call_quota` in
  `tests/src/desktop_control.rs`).

A raw click is classified by where it lands. On a named element it is
governed as that element, so a click on "Delete account" needs the same
approval as pressing it. On nothing the tree names it is **unresolved** and
needs approval, unless the application is in `allow_unresolved_in`. The
approval context carries the 96-pixel region around the point, and
`DesktopManager::preview_region` captures that region for a UI to show.

### Images on messages

`StandardMessage` has `attachments: Vec<ImagePart>`. An `ImagePart` is a
media type and a `sha256:` reference into the agent's attachment store
(`<data_dir>/attachments/<agent>/`); the bytes are not in the conversation.
`ui_screenshot` returns such a reference, and the executor attaches it to the
tool result.

When a request is built, the connector resolves at most 4 images (the
newest), each at most 5 MiB, and only for a model whose capabilities report
`vision` on an adapter that can send them. OpenAI-shaped adapters send
`image_url` parts; because a `tool` message cannot hold an image there, a
tool result's image follows in a user message. The Anthropic adapter sends
image blocks, inside the `tool_result` for a tool result. For every other
model, and for images that are older, too large or missing, the message gets
a text note that an image was omitted. Images are not downscaled.

### Raw input and its limits

The raw tools are registered but not offered, and refuse to run, unless
`[desktop] raw_input = true`.

- Coordinates are relative to the window's top-left corner and must be
  inside the window.
- Synthesised input goes to whatever has focus. The kernel requires the
  target window to have keyboard focus when it checks, and the helper checks
  again immediately before sending. If focus moved, nothing is sent. A small
  window remains between the helper's check and the X server acting on the
  event.
- A key chord with Ctrl, Alt or Super needs approval, and so does typed text
  that contains a line break (class `send`: it submits or executes).
- On Linux the helper uses the AT-SPI device event controller, which uses
  XTest. This works for X11 clients. Under Wayland it reaches only XWayland
  clients; native Wayland windows need the desktop portal (RemoteDesktop and
  ScreenCast), which asks the user for consent and is not implemented. The
  same applies to screenshots and to `ui_focus`.

### Sessions and isolation

`session = "current"` drives the session the helper is started in. It
requires an interactive approver: the interactive CLI sets that, headless
and one-shot modes do not, and an unattended run is refused.

`session = "isolated"` makes the launcher start a private `Xvfb` display, a
private `dbus-daemon` session bus and a private runtime directory
(`XDG_RUNTIME_DIR`, removed when the session ends), and the helper inside
them. `DISPLAY`, `WAYLAND_DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`,
`AT_SPI_BUS_ADDRESS`, `XAUTHORITY`, `XDG_SESSION_ID` and `XDG_RUNTIME_DIR`
are replaced by the session's own values or removed. The
accessibility bus is the private one. Applications for the run are started
with `HelperLauncher::isolated_environment()`. The user's windows are not on
that display or that bus, so the agent can neither see nor drive them.
Unattended runs must use this mode. It needs `Xvfb` and `dbus-daemon`.

This is display- and bus-level separation. The helper and the applications
still run as the same operating-system user: they share its files, network,
keyrings on disk, and processes. A virtual machine would add a separate
kernel, file system, network identity and user accounts, and a snapshot to
return to. Starlings does not provide one and does not claim that isolation.

Two limits apply in both modes: `max_actions_per_minute` (changing calls) and
`max_run_secs` (from the moment an agent takes the seat). When the duration
is reached every desktop call fails until an operator resumes.

### Desktop limits

- Keyword rules are heuristics, as in the browser. An unlabelled button in an
  ordinary application is classified `input`.
- The accessibility tree is what the application publishes. An application
  can publish a name that does not match what it draws.
- Applications without accessibility support show an empty tree; only vision
  and raw input reach them.
- One agent holds the desktop at a time.
- Multi-monitor layouts, drag, scroll wheels, right click and double click
  are not implemented.

## Tests and CI

- `tests/src/browser_control.rs`, `tests/src/browser_action_props.rs` and the
  kernel unit tests run in the default workspace test with a fake driver.
- `tests/src/browser_chromium.rs` drives a real Chromium and runs only with
  `cargo test -p integration-tests --features browser`. Each test prints a
  reason and returns when no executable is found
  (`STARLINGS_BROWSER_EXECUTABLE`, else `/opt/pw-browsers/chromium`). These
  tests set `no_sandbox = true` because they were written on a container that
  runs as root; nothing outside the tests sets it.
- The `Real browser (Chromium)` job in `.github/workflows/ci.yml` runs them
  on GitHub's `ubuntu-latest` runner: it installs the Chromium revision pinned
  by `crates/tauri-app/ui/package-lock.json` with Playwright, points
  `STARLINGS_BROWSER_EXECUTABLE` at it, sets `STARLINGS_REQUIRE_BROWSER=1` so a
  missing browser fails instead of skipping, runs
  `cargo test -p integration-tests --features browser --locked browser_`, and
  runs Clippy over the feature-gated code. Playwright 1.65.2 installs Chrome
  for Testing 159.0.8154.6.
- Chrome compatibility: the real-browser tests pass with Chrome for Testing
  131.0.6778.85, 151.0.7922.34, 158.0.8127.107 (stable on 2026-12-06) and
  159.0.8154.6. The driver does not disable Chrome's `OptimizationHints`
  feature: with it disabled, Chrome 151 stops answering the page session once
  a document has loaded, so every navigation timed out.
- `sessions_are_isolated_downloads_denied_and_processes_reaped` is the one
  test the extended-security qualification cites (with Chromium's own sandbox
  on, `STARLINGS_BROWSER_SANDBOX=1`): agent A's cookie is not sent for agent
  B, a page that starts a download and an attachment navigation leave no file
  in the temporary directory, the working directory, the home directory or
  `~/Downloads`, and a cancelled navigation, an agent kill and an agent stop
  each leave no Chromium process (found by profile path and descendants) and
  no profile directory.
- `a_restart_reaps_the_chromium_a_crashed_run_left` starts a real Chromium
  on a profile under a store's directory, as a crashed run leaves it, and
  checks that the next start of that store kills it and every helper process
  and removes the profile; `browser_control.rs` checks the same with a
  stand-in process and that another store's browser keeps running.
- Default-suite tests prove that runtime discovery lists the browser
  provider only while it is available, that an agent without
  `CAP_NET_ACCESS` is refused before a browser starts, and that URL
  credentials, query strings and fragments reach no error, audit record or
  log line. `kernel::netfilter` tests prove the proxy resolves a name once
  per connection and refuses a later private answer before connecting.

### Desktop

- `tests/src/desktop_control.rs`, `tests/src/desktop_action_props.rs`,
  `tests/src/vision_attachments.rs` and the kernel unit tests run in the
  default workspace test: a fake driver, `wiremock` providers, and the
  helper protocol over an in-memory stream.
- `tests/src/desktop_atspi.rs` runs only with
  `cargo build -p starlings-resources --features desktop` followed by
  `cargo test -p integration-tests --features desktop desktop_atspi`. It
  starts the real helper in an isolated session, starts a GTK 3 application
  there, and through the kernel tools lists it, reads its tree, presses a
  button, sets text, enters a password with approval, takes screenshots,
  focuses the window, clicks, types, presses a key and a chord, and throws
  the kill switch, checking the helper process is gone. Each test prints
  `SKIPPED` with the reason and returns when a requirement is missing, or
  fails when `STARLINGS_REQUIRE_DESKTOP_TESTS` is set.
- The canvas test in the same file
  (`a_canvas_task_completes_with_vision_and_the_unresolved_click_waits_for_approval`)
  is the #485 task: a GTK application draws two squares on a drawing area,
  which the tree shows as one unnamed element. `ui_locate` "the red square"
  goes through `ModelGrounder` and the connector to a scripted
  OpenAI-compatible endpoint that finds the red pixels in the real X
  screenshot it is sent and answers a box in pixels. The candidate is
  unresolved; `ui_click_at` there is refused with "requires User approval"
  and the application sees no click; after the exact click is approved it
  runs once and the application reports `clicked: red`.
- Not exercised anywhere: `select`, `expand` and `scroll` on a real
  application; window activation under a window manager; any Wayland
  compositor; `session = "current"` against a real desktop; a real vision
  model on the canvas task.
- The CI job `desktop-atspi` runs these tests on Ubuntu with `xvfb`,
  `dbus`, `at-spi2-core`, `libatk-adaptor`, `python3-gi`,
  `python3-gi-cairo` and `gir1.2-gtk-3.0`, and
  `STARLINGS_REQUIRE_DESKTOP_TESTS=1`.
- The live step left for the canvas task: run the same test with the
  scripted endpoint replaced by a real vision model, that is, point
  `[desktop.grounding]` (`provider`, `model`, `base_url`) at a hosted or
  local vision model and let an agent model drive `ui_locate` and
  `ui_click_at` from the prompt "click the red square" with an approver
  attached. It needs a model endpoint and a Linux host with the packages
  above; the Qwen3-VL runs in [LIVE_ACCEPTANCE.md](LIVE_ACCEPTANCE.md)
  (fault 3) are the closest so far.
  `cargo clippy -p starlings-resources -p integration-tests -p starlings-cli --features desktop --all-targets`
  covers the feature-gated code.

## Computer use

Computer use (`ResourceType::ComputerUse`, kernel module `computer_use`) is
screen capture, pointer and keyboard on a whole display. Unlike desktop
control it is never pointed at the user's session: each agent gets its own
isolated display, opened on its first call and closed when the agent stops.
It is **experimental and excluded from the v1 promise** until the
independent security review in #127; see
[PROVIDER_MATRIX.md](PROVIDER_MATRIX.md).

| Tool | Operation | Arguments |
|---|---|---|
| `computer_screenshot` | `screen_capture` | none |
| `computer_move` | `pointer_move` | `x`, `y` (display pixels) |
| `computer_click` | `pointer_click` | `x`, `y`, `button` (`left`, `middle`, `right`) |
| `computer_key` | `key_press` | `keys`, one chord such as `ctrl+s` |
| `computer_type` | `key_type` | `text`, at most 1,024 bytes |

Every call:

- needs `CAP_COMPUTER_USE`, which only the `full-access` profile holds, and
  the `computer_use` MAC action. The default policy denies that action ahead
  of every allow rule, so an operator enables it with rules placed before
  the defaults (`kernel::computer_use::mac_allow_rules`, or the same lines at
  the top of a policy file). No network capability is involved;
- needs an exact, single-use grant from the operator at the machine, also
  for trusted agents: the interactive CLI's `/peripheral` command lists the
  waiting call (by its opaque target identity) and grants it once. A turn
  never pauses to ask a conversation client, `approve_tool_call` refuses
  these tools, and the sandbox admits the call only with the consumed grant;
- names the constant target `computer-use:display`, never a host display;
- runs one at a time (admission limit 1) with a 10-second deadline, after
  which the session is closed.

Bounds are checked in the kernel and fail closed: a point outside the
display is refused (never clamped); typed text is 1 to 1,024 bytes without
control characters other than newline and tab; a chord is at most three
modifiers and one key; a screenshot must be a PNG of exactly the display's
size and at most 5 MiB. The PNG goes to the kernel attachment store; the
result and the audit record carry its size, SHA-256 digest and reference,
never its bytes, and typed text is recorded as a byte count.

Teardown: a revoked grant, a dropped turn, an agent stop or kill, a failed or
timed-out operation and kernel shutdown each close the session.

The kernel's driver (`kernel::computer_use::HelperDisplayDriver`) starts one
`starlings-desktop-helper` per agent through `HelperLauncher::isolated`,
which refuses any session but a fresh isolated one (see
[Sessions and isolation](#sessions-and-isolation)). The helper reports its
session in the handshake and refuses every display operation unless it was
started isolated (`STARLINGS_DESKTOP_SESSION=isolated`); the driver refuses a
helper that does not report one. Closing the session kills the helper and
the bus, stops Xvfb (so it removes its socket and lock file) and removes
the runtime directory. The Linux backend is the AT-SPI2 device event
controller (pointer and keyboard) and X11 (whole-screen capture). The
`starlings` CLI installs the driver for the same helper desktop control uses
(`[desktop] helper`, `STARLINGS_DESKTOP_HELPER`, then beside `starlings`;
build it with `cargo build -p starlings-resources --features desktop`), and
the configuration turns computer use on:

```toml
[computer_use]
enabled = true
# Allow rules for the `computer_use` MAC action, placed ahead of the MAC
# policy (whose defaults deny it). Leave empty to decide in a policy file.
allow_profiles = ["full-access"]
```

`starlings computer-use install [--profile NAME]` writes those two settings,
`starlings computer-use doctor` checks each requirement (platform, settings, helper,
`Xvfb`, `dbus-daemon`, whether an isolated session can open) and names the fix, and
`starlings computer-use permissions` says what the system and Starlings must allow.

An embedding does the same with
`AgentKernelImpl::install_computer_use_driver` and
`set_computer_use_enabled(true)`. Runtime discovery lists the provider only
while a driver is installed, computer use is enabled and the driver is
available (the helper, `Xvfb` and `dbus-daemon` are found).

Not available: macOS and Windows have no isolated backend
(`HelperDisplayDriver` reports itself unavailable there, so the provider is
not discovered, and the helper's platform driver refuses every operation);
Wayland; multiple displays; drag, scroll and double click.

### Computer-use tests

- `tests/src/computer_use.rs` and the `computer_use`, `desktop::helper` and
  `sandbox` kernel unit tests run in the default workspace test with a fake
  display driver and the helper protocol over an in-memory stream: the gate
  refuses before a display opens, every operation needs a consumed grant
  (trusted agents included), bounds fail closed, a revoked call, a stop and
  a kill each close the session and remove its directory, screenshot bytes
  reach no result, error, audit record or log line, discovery follows
  availability, the helper refuses display operations outside an isolated
  session, and an isolated command carries none of the user session's
  variables.
- `tests/src/computer_use_live.rs` (feature `desktop`, Linux) enables
  computer use through `[computer_use]` and the CLI's driver wiring, starts
  the isolated display through the real helper, takes a screenshot, clicks,
  types, kills the agent while a capture is in flight, and checks that no
  helper, Xvfb, bus or AT-SPI process and no session directory, X lock file
  or X socket is left. It prints `SKIPPED` and returns when a requirement is
  missing, unless `STARLINGS_REQUIRE_DESKTOP=1`.
- `.github/workflows/computer-use-qualification.yml` (manual and weekly, on
  GitHub's `ubuntu-latest`) installs `xvfb`, `dbus`, `at-spi2-core` and
  `libatk-adaptor`, runs that test with `STARLINGS_REQUIRE_DESKTOP=1`, and
  writes `target/qualification/computer-use.json` with
  `production_claim_allowed: false`. Until it has passed, no platform is
  claimed for computer use.
