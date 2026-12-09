# Messaging gateway, scheduled jobs and profiles

`starlings gateway` lets you talk to your agent from Telegram, Discord, Slack
or email, and runs scheduled jobs. It is a client of the same conversation
hub as `starlings` itself: every chat is a thread, every tool call goes
through the syscall gate, and approvals are exact and single-use.

## Set up a platform

```sh
starlings gateway setup telegram   # or discord, slack, email
```

Setup asks for the platform's token (or the mail password), checks it with
one call, keeps it in the system credential store (macOS Keychain, Windows
Credential Manager, Linux Secret Service; `credentials.json` beside the
configuration, readable only by you, where there is none), turns the
platform on in `gateway.toml` beside the configuration, and prints a pairing
code. Tokens are never written to `gateway.toml`.

`starlings slack manifest` prints the Slack app manifest with Socket Mode, these
scopes and the message events; paste it at api.slack.com/apps (Create New App, From a
manifest), install the app, and give setup its two tokens.

| Platform | What you need | How messages arrive |
|---|---|---|
| Telegram | a bot token from @BotFather | Bot API long polling |
| Discord | a bot token; the Message Content intent on; the bot invited to your server | the bot gateway (WebSocket) |
| Slack | an app with Socket Mode, a bot token (`xoxb-`: `chat:write`, `channels:history`, `im:history`, `files:read`) and an app-level token (`xapp-`: `connections:write`) | Socket Mode (WebSocket) |
| Email | an address, IMAP (993, TLS) and SMTP (465 TLS or 587 STARTTLS) servers, a password, and the name your mail server writes in `Authentication-Results` | the inbox is polled every 30 s |

Then run it:

```sh
starlings gateway          # Ctrl-C stops it
starlings gateway status   # what is set up, paired and running, and the jobs
```

## Pairing and who may talk

Until a platform has an owner, the bot answers nobody. `starlings gateway
pair <platform>` (setup does it too) prints a one-time code such as
`K7QM-3XWP`; send `/pair K7QM-3XWP` to the bot from your own account within
an hour. That account becomes the platform's owner. Codes are used once, are
stored only as a digest, and five wrong tries lock pairing for an hour.

Other people can talk to the agent only if their user id (an email address
for email) is in the platform's `allowed_users`:

```toml
# gateway.toml
[telegram]
allowed_users = ["123456789"]
```

Only the owner answers approval requests and questions, unless `approvers`
names more people: each one also on `allowed_users` may approve or deny a
call (not answer questions), and the gateway gives that answer as the owner's.

```toml
[telegram]
allowed_users = ["123456789", "555"]
approvers = ["555"]
```

Anyone else is told once that they are not on the allow-list, with their id,
and nothing else happens. Messages from bots, the gateway's own included,
are ignored.

## Chats

Each chat or channel is its own conversation with its own agent and managed
workspace. In a chat:

| Command | |
|---|---|
| `/new` | start a new conversation in this chat |
| `/stop` | stop the answer being written |
| `/pair <code>` | become the owner |
| `/help` | the commands |

A message sent while an answer is being written joins that turn.

On Telegram, Discord and Slack the answer appears at once as `…` and is
edited as it streams (`edit_interval_ms`, default 1000). Email replies are
sent when the answer is complete.

Files you send (documents and photos on Telegram, attachments on Discord,
Slack and email, up to 20 MB each) are saved in the conversation's
workspace under `attachments/`, and the agent is told their names.

## Voice messages

Voice notes go through the gateway's speech service, the one voice path of
the gateway: a voice note or audio file is transcribed by it before the
agent sees it (`[voice] voice_messages`), and with `[voice] auto_tts` the
answer is also spoken by it and sent as audio where the platform takes
audio. The service is built from the `[voice]` settings, so the providers,
including realtime and plugin providers, are the ones in
[VOICE.md](VOICE.md).

## Approvals and questions

A call that needs approval arrives in the chat with **Approve** and
**Deny** buttons; a question from the agent arrives with a button per choice,
or takes your typed reply. You can also type `approve` or `deny`.

Only the paired owner's answer is accepted. The conversation is started as
the owner, and every answer is checked by the conversation hub's answer rule
against the person who pressed the button or typed the reply; anyone else,
allowed or not, is told that only the owner can answer, and the call does not
run. An approval covers exactly that one call.

Mail has no buttons, and a sender address can be forged, so by email:

- an approval request carries a one-time token, and the reply must be
  `approve <token>` or `deny <token>`; the token only reached the owner's
  mailbox;
- mail is accepted only when your receiving mail server vouches for its
  sender: the topmost `Authentication-Results` header written by that server
  (`authserv_id` in `[email]`, asked by setup; every other such header is
  ignored, since a sender can add its own) must report `dmarc=pass` for the
  From address's domain, or `dkim=pass` with a signing domain aligned with
  it. SPF alone is never enough, and a missing or malformed header means the
  mail is ignored (`require_authenticated = true`, the default).

A request nobody answers is denied after 10 minutes (questions proceed
unanswered after 30).

## Scheduled jobs

```sh
starlings jobs add "every day at 9am" "Summarize my unread issues" --deliver telegram:123456789
starlings jobs list
starlings jobs pause <ID>
starlings jobs resume <ID>
starlings jobs run-now <ID>
starlings jobs remove <ID>
```

Schedules: a cron expression (`0 9 * * 1-5`, names allowed), an interval
(`30m`, `every 2h`, `hourly`, `daily`), a day and time (`every monday at
9am`, `weekdays at 18:00`, `every mon, wed and fri at noon`) or a single
time (`in 45m`, `at 2026-12-24 09:00`, an RFC 3339 time). Times without a
zone are local.

Jobs are kept in the Starlings database and run while `starlings gateway`
runs (it checks every second). While the gateway is running it owns the
database; `starlings jobs` then hands its command to the gateway and shows
the answer.

Each run is a headless turn on the job's own conversation: nobody is asked
anything, so only what needs no person runs (read-only tools, and commands
contained in the job's private workspace when `[sandbox.contained_commands]
approve` is on). The answer goes to `--deliver`, or, for a job the agent
created, to the chat it was asked from.

A run is claimed in the database before it starts, so it never starts twice,
also across a restart or a second gateway. After the gateway was stopped, a
recurring job that missed its times runs once and continues from now; a
one-off job more than two minutes late is marked `missed` and not run.

An agent can ask for a job with the `schedule_job` tool. Creating a job
always needs your approval of that exact call, in the chat or the
interactive client; a headless run cannot create one.


## A local model proxy

`starlings gateway proxy start` serves an OpenAI-compatible endpoint on this
machine over every provider you have signed in to (`starlings auth login`) or
stored a key for, so other programs use your models through one address and
one key. A request goes straight to the provider; it is not an agent turn.

```bash
starlings gateway proxy providers        # what it would serve
starlings gateway proxy start            # http://127.0.0.1:7791/v1
starlings gateway proxy status
curl -s http://127.0.0.1:7791/v1/chat/completions \
  -H "Authorization: Bearer $STARLINGS_PROXY_KEY" \
  -d '{"model":"anthropic:claude-haiku-5-5","messages":[{"role":"user","content":"hi"}]}'
```

Routes: `GET /v1/models` (each provider's default model as
`provider:model`), `POST /v1/chat/completions` (messages, tools and tool
calls; `stream: true` sends the answer as one chunk), and `GET /health`
without a key. A model without a known `provider:` prefix is a model of the
configured provider. Live-tested on 2026-12-09 with claude-haiku-5-5
(Anthropic): one completion through the proxy answered in 0.6 s. The key is `STARLINGS_PROXY_KEY`, else `[proxy] key`,
else one generated on the first start (printed once, kept in
`<data_dir>/proxy/key`).

```toml
[proxy]
bind = "127.0.0.1:7791"
key_env = "STARLINGS_PROXY_KEY"
allow_remote = false     # true to listen on a non-loopback address (no TLS)
providers = []           # empty: every signed-in provider
max_body_bytes = 33554432
```

## Profiles

A profile is a separate configuration, data directory (database,
workspaces, gateway state, jobs) and set of stored keys.

```sh
starlings profile create work            # --clone copies this profile's configuration, not its keys
starlings --profile work setup
starlings --profile work gateway
STARLINGS_PROFILE=work starlings jobs list
starlings profile use work               # the default when neither --profile nor STARLINGS_PROFILE is set
starlings profile list
starlings profile delete work --yes
```

Names are 1-64 lowercase letters, digits, `-` or `_`. The `default` profile
uses the plain directories; profile `NAME` uses `profiles/NAME` under the
configuration and data directories. Keys stored in the system credential
store are kept under `NAME/…`, so profiles never read each other's keys.
`STARLINGS_CONFIG` still names one configuration file and overrides the
profile's.

One Starlings process at a time owns a profile's database, so an
interactive `starlings` session and `starlings gateway` cannot share a
profile; give the gateway a profile of its own if you want both running.
