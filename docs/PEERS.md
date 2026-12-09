# Peers

A peer is another agent this user can send a message to: another machine's
`starlings gateway` serving A2A, or any agent that speaks the A2A
`message/send` call. Peers are kept in `peers.toml` beside the configuration
file, written owner-only.

```bash
starlings peer add lab https://lab.example:7790 --token-env LAB_A2A_TOKEN \
    --description "the build machine"
echo "$TOKEN" | starlings peer add laptop http://laptop.lan:7790 --token-stdin
starlings peer list            # --json for scripts
starlings peer send lab "run the nightly tests and tell me what failed"
starlings peer send lab --context ctx-123 "and the flaky ones?"
starlings peer remove laptop
```

`URL` is the peer gateway's address (the A2A endpoint `/platforms/a2a/` is
added) or the A2A endpoint itself. `add` reads the peer's agent card
(`/.well-known/agent-card.json`) and says whether it answered; the peer is
saved either way. The token is sent as `Authorization: Bearer`; give it as an
environment variable (`--token-env`, nothing secret in the file) or store it
(`--token-stdin`).

`send` waits for the answer with no time limit of its own (`--timeout SECS`
sets one), prints it, and prints on standard error the context id that
continues the conversation.

```toml
# peers.toml
[[peer]]
name = "lab"
url = "https://lab.example:7790"
token_env = "LAB_A2A_TOKEN"
description = "the build machine"
```
