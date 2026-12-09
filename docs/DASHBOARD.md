# Web dashboard

`starlings dashboard` serves the desktop app's chat UI in a browser, on the
same chat backend as every other surface.

```bash
starlings dashboard                 # start in the background, print the address
starlings dashboard start --port 8080 --host 127.0.0.1
starlings dashboard start --foreground   # stay attached; Ctrl-C stops
starlings dashboard status          # running? where? which accounts? (--json)
starlings dashboard stop
```

The printed address carries the dashboard's token in its fragment
(`http://127.0.0.1:7780/#token=...`); the UI keeps it for the tab and sends
it with every call. A background dashboard writes its address, token and
process id to `<data_dir>/dashboard/state.json` (owner-only) and its output
to `<data_dir>/dashboard/dashboard.log`; `status` checks that the process is
alive and that `/api/health` answers, and `stop` ends it.

## Accounts

People who should not get the token can have an account and sign in at
`/login`:

```bash
starlings dashboard register ada            # asks for the password twice
echo "$PASSWORD" | starlings dashboard register ada --password-stdin
starlings dashboard password ada            # change it; ends ada's sessions
starlings dashboard users                   # accounts and open sessions
starlings dashboard sign-out ada            # end ada's sessions (--all: everyone's)
starlings dashboard remove ada
```

A sign-in starts a session that lasts `session_hours`; the browser is sent
to the UI with the session token in place of the dashboard token. `POST
/api/logout` with a session token ends that session. Accounts are kept in
`<data_dir>/dashboard/accounts.json`, owner-only: a password as
PBKDF2-HMAC-SHA256 (210,000 rounds, random salt), a session only as the
SHA-256 of its token. A password needs at least 8 characters. Accounts added
while a dashboard runs can sign in at once. `starlings-server` with
`STARLINGS_SERVER_WEB` offers the same sign-in.

## Settings

Every option is a key of `[dashboard]` and a flag of `start`:

```toml
[dashboard]
host = "127.0.0.1"        # --host
port = 7780               # --port (0 picks a free port)
allow_remote = false      # --allow-remote: accept a host that is not loopback
require_login = false     # --require-login: refuse the dashboard token, accounts only
session_hours = 720       # --session-hours
# ui_dir = "/path/to/crates/tauri-app/ui/dist"   # --ui-dir
```

A non-loopback `host` is refused unless `allow_remote` is set; put TLS in
front of it then, since the dashboard itself speaks plain HTTP. Requests
must name the address the dashboard listens on (no DNS rebinding) and come
from its own origin.
