# Approvals

Some tool calls need an approval before they run (where they do is decided by
the security mode, the permission profile and the policy; see
[SANDBOX.md](SANDBOX.md) and [POLICY.md](POLICY.md)). `[approvals]` chooses
who answers those requests. Whatever answers, the syscall gate still decides
the call and an approval is an exact, single-use grant for that one call.

```toml
[approvals]
mode = "manual"              # "manual", "smart" or "off"; unset: off in open mode, manual in guarded
smart_deny = "deny"          # smart: "deny" a call the screen judges dangerous, or "ask" you
screen_timeout_secs = 30     # smart: after this the request goes to you

[[approvals.always_allow]]   # approved in every mode, without asking
tool = "run_command"
argv = ["git", "status"]     # exact words; end with "*" for any further arguments

[[approvals.always_allow]]
tool = "write_file"
path = "docs/*"              # a file, or "dir/*" for anything under dir
```

| Mode | What happens to a request |
|---|---|
| `manual` | You answer it (once, a session rule, or deny). |
| `smart` | A second model reads the call and answers APPROVE, DENY or ESCALATE. Approved calls run, denied ones are refused with the reason (or put to you with `smart_deny = "ask"`), uncertain ones are put to you with the screen's note. If the screen fails or times out, you decide. |
| `off` | Every request a user may approve is approved. |

**The security mode decides the default** ([SECURITY_MODES.md](SECURITY_MODES.md)).
`Config::effective_approval_mode` is the one place that decides: an
`[approvals] mode` that is set (in the file, by `--approvals` or `--yolo`)
wins; unset, open mode means `off` and guarded mode `manual`. In open mode
with the mode resolving to `off`, the syscall gate itself approves every call
that needs an approval, administrator ones included, and the receipt records
`approval_source = "mode:open"`; no request reaches this table. Set
`mode = "manual"` or `"smart"` in open mode to have requests answered as
below while keeping the rest of open mode (host commands, every tool).

In every mode, a call that needs an administrator's approval goes to a
person, and a request that no person can see (a headless run) is denied
unless an allow rule, `off` or the screen answers it.

The screen runs on `[models] approval` when set, else the auxiliary model
(`[models] auxiliary`), else the agent's own model. It sees the call as you
would (secrets masked) inside a fenced block, is told the text is untrusted,
and only a reply that begins with one of the three words counts: anything
else is ESCALATE.

An allow rule covers a command only when its words match exactly (or up to a
final `*`) and the call asks for no `escalation`, `cwd`, `background` or
`pty`, unless the rule lists that option in `options`:

```toml
[[approvals.always_allow]]
tool = "run_command"
argv = ["cargo", "test", "*"]
options = ["cwd"]
```

Change the mode for one run with `starlings --approvals smart`, or during a
session with `/approvals manual|smart|off` (`/approvals` alone shows it and the
rules; `--save` writes `[approvals]`). In the chat, `a` at an approval prompt
keeps that exact call as a rule for the workspace (`digest` and `workspace`
keys), and `/approvals allow TOOL WORD… *` or `/approvals allow TOOL path PATH`
keep prefix rules for it. Rules never answer a sub-agent's call.

`starlings approvals test run_command '{"command":"git","args":["status"]}'`
says what these settings do with a call, and `starlings security audit` lists
settings that weaken security (`--fail-on high` for CI). It also checks the
project's security advisories (GitHub's advisory feed for the repository, or
`[security] advisories_url`; `""` or `--no-advisories` skips it) and lists
every advisory whose affected versions include the running one, with the
release that fixes it.

## Secrets in a password manager

```toml
[secrets]
provider_key = "op://Private/Anthropic/credential"   # 1Password (`op read`)
env = { DAYTONA_API_KEY = "bw://daytona" }           # Bitwarden (`bw get password`)
```

References are read once at start with the password manager's own command
(`op` or `bw`, signed in); the values are never written to the configuration.
`bw://ITEM/FIELD` takes `password` (default), `username`, `totp` or `notes`.

## Prompt-injection scan

`[project_instructions] injection_scan` scans `AGENTS.md` / `CLAUDE.md` text
for instructions aimed at the model (overriding earlier instructions, hiding
actions from the user, skipping approvals) and for invisible characters:
`warn` (default) reports them at start and keeps the files, `block` leaves the
files out, `off` does not scan.

`[security] injection_scan` (same values, default `warn`) does the same for
scheduled job prompts, checked before each run (`block` refuses the run and
records why), and for memory entries brought in by `starlings import` (`block`
skips the entry).

## Privacy redaction

```toml
[privacy]
redact_emails = false          # e-mail addresses -> [redacted email]
redact_phone_numbers = false   # 555-123-4567, (555) 123-4567 -> [redacted phone]
logs = true                    # where they apply, once one is on
receipts = true                # text previews kept in signed receipts
outbound = true                # messages the gateway sends to chat platforms
```

Keys and tokens are always masked in receipts and logs where they are
recognised; these settings add personal data.

## Emergency stop

`starlings pause [--reason TEXT]` stops every agent of this installation: no
tool call and no turn starts, on any surface (CLI, chat, server, gateway,
scheduled jobs, desktop, dashboard) or in any process that shares the data
directory, until `starlings unpause`. A step already past the check finishes.
The switch is `emergency-stop.json` in the data directory, so it survives a
restart; `starlings pause --status` shows it. The same switch is
`/emergency stop [REASON]` and `/emergency resume` in the chat, the dashboard
button on the jobs page, and `/pause [REASON]` / `/resume` from the gateway's
paired owner.

## File writes

```toml
[files]
write_approval = "protected"   # "off", "protected" or "all"; unset: protected in
                               # guarded mode, off in open mode
protected = ["AGENTS.md", "CLAUDE.md", "GEMINI.md", ".cursorrules",
             ".cursor/rules/**", ".github/copilot-instructions.md", ".starlings/**"]
```

With `protected`, writing or deleting one of these files (a name matches at
any depth; `dir/**` covers everything under a directory) needs an approval;
with `all`, every file write does. Open mode does not approve these calls by
itself: you, an `always_allow` rule or the `smart` screen answer them.

## Encrypted vault

`starlings vault init` makes `vault.json` in the data directory: every secret
in it is sealed with ChaCha20-Poly1305 under a key derived from your
passphrase (PBKDF2-HMAC-SHA256, 600,000 rounds), and the file is readable by
you only. `starlings vault set NAME`, `list` and `remove` manage it; the
passphrase comes from `[vault] passphrase_env`, else
`STARLINGS_VAULT_PASSPHRASE`, else a hidden prompt.

```toml
[vault]
passphrase_env = "STARLINGS_VAULT_PASSPHRASE"   # unlock at start
```

In a chat, `/vault unlock` unlocks it for the session (the passphrase is taken
from the environment, never typed into the chat), `/vault lock` drops the key
from memory, `/vault` shows which. While it is unlocked the kernel serves it
as a credential store (the same interface as the operating system's store).
