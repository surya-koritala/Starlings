# Desktop app: tray, notifications, keys, updates and panes

The desktop app keeps its own preferences in `desktop.toml`, beside the
configuration file, so every profile has its own. The Desktop section of the
app's settings edits the file; it can also be edited by hand while the app is
closed. A missing file means the defaults below; a key that is not listed is
an error, shown in the settings.

```toml
[tray]
enabled = true            # tray icon with Show, New conversation, Quick entry,
                          # Check for updates and Quit
close_to_tray = false     # closing the window keeps the app running in the tray
minimize_to_tray = false  # minimising the window hides it
start_minimized = false   # start with the window hidden

[notifications]
enabled = true
only_unfocused = true     # only while the window is not in front
turn_finished = true
approval_needed = true
question_asked = true
job_finished = true
update_available = true

[shortcuts]
quick_entry = "CmdOrCtrl+Shift+Space"   # works in every application
quick_entry_enabled = true
command_palette = "CmdOrCtrl+K"
new_conversation = "CmdOrCtrl+N"

[hud]
enabled = false           # a small always-on-top window with the current activity

[updates]
channel = "stable"        # or "preview"
auto_check = true         # at start, then every interval_hours
interval_hours = 24
# endpoint = "https://…/latest.json"   # another manifest address, tried first

[terminal]
enabled = true
# shell = "/bin/zsh"      # default: $SHELL, or cmd on Windows

[preview]
enabled = true
```

The tray options other than `enabled` apply only while the tray icon is
shown, so a window can never be hidden with no way back.

## Tray

Closing the main window quits the app unless `close_to_tray` is set. Quit in
the tray menu always quits.

## Notifications

The app notifies when an answer is finished, when an approval is needed,
when the agent asks a question, when a scheduled job has run and when an
update is available. Each can be turned off. The web dashboard has the same
settings without the update one; they are kept in the browser, which asks
for permission the first time.

## Quick entry and keys

The quick-entry key opens a small window from any application. Enter starts
a new conversation with the message and the answer streams in that window;
"Open in the main window" continues there. Esc hides it. A turn that needs
an approval or an answer says so and is continued in the main window.

If the system refuses the key (another application holds it, or the desktop
environment does not offer global keys to applications), the settings say
why and the tray's Quick entry item still opens the window.

## Updates

On both channels an update installs only when its artifact carries a valid
signature of the key built into the app, and only after you review it in
Settings. The channel and `endpoint` choose where the update manifest is
read from, never which key is trusted:

| Channel | Manifest addresses, in order |
|---|---|
| `stable` | the built-in address (`releases/latest/download/latest.json`) |
| `preview` | `releases/download/preview/latest.json`, then the built-in address |

An `endpoint` must be an `https://` address and is tried before the others;
for a copy of the release workflow's update feed on another host, set it to
`https://HOST/stable/latest.json` or `https://HOST/preview/latest.json`.
The preview address answers once a maintainer uploads the feed's
`preview/latest.json` to the `preview` release (see
[DESKTOP_DISTRIBUTION.md](DESKTOP_DISTRIBUTION.md#update-channels)); until
then the preview channel resolves to the stable manifest.

## Terminal pane

The terminal pane runs each line in your own shell, as you, and shows its
output; the working directory follows `cd`, and Stop ends the command and
what it started. It is a line-at-a-time shell, not a full terminal emulator:
programs that need a terminal screen (editors, pagers) do not work in it.
It is yours, not the agent's: agents cannot reach it, and their commands
keep going through the kernel's gate and sandbox as before. Only the main
window can use it, and `[terminal] enabled = false` turns it off.

## Preview pane

The preview pane shows a page served on this computer (`localhost` or
`127.0.0.1`) or an `.html`, `.htm` or `.svg` file, in a sandboxed frame. A
previewed file may run its own inline scripts but cannot load resources from
other addresses. On the web dashboard the pane previews a file you choose
and links to local addresses, because the dashboard's content policy embeds
no other origin.

## Pages

The app has the web dashboard's pages (see `docs/SERVER_QUICKSTART.md`,
"Web dashboard"): sessions, analytics, usage, jobs, models, configuration,
keys, channels, plugins, skills, MCP, profiles, files, logs, terminal and
preview, system and preferences, besides the agent dashboard, agent status
and these desktop settings.

## Appearance, language and voice

Preferences sets the theme (dark, light, midnight, high contrast, or the
system's), the font, the text size and an optional moving star background
(still when the system asks for reduced motion), and the interface language
(17 languages; see the dashboard's Language section). With speech support in
the system's web view, a microphone button in the chat turns speech into a
message and answers can be read aloud with a chosen voice and speed.

## Another server

Preferences → Backend points the app at a `starlings-server` elsewhere (a
server, a cloud machine, or one reached through SSH port forwarding) with its
dashboard address and token; the server must list the app's origin
(`tauri://localhost`, or `http://tauri.localhost` on Windows) in
`[dashboard] allowed_origins`. "Use the local
backend" switches back.

"Through SSH" reaches a server that listens only on its own loopback
address: the app runs `ssh -N -L` (with your SSH keys and agent; it never
asks for a password) from a free local port to the dashboard port there,
uses the forwarded address as the backend, and opens the tunnel again at
the next start. `STARLINGS_SSH` names another `ssh` program.

## Pet

Preferences → Pet puts the terminal chat's pet (`chat.pet`, `/pet`) in a
corner of the window; it looks busy while a turn runs. A click hides it
until the next start.

## Not available

Haptic feedback: the desktop platforms expose none to the app.
