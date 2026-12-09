# Provider sign-in and stored keys

`starlings login` signs in to a model provider through its OAuth server and
keeps the tokens where `starlings setup` keeps API keys: the operating
system's credential store (macOS Keychain, Windows Credential Manager, the
Linux Secret Service), else an owner-only file. `starlings auth` manages
stored keys and key pools. Nothing here prints a key or a token.

```text
starlings login                       List the sign-ins and which are in use
starlings login NAME [--device] [--no-browser]
starlings logout NAME | --all
starlings auth list [--json]          Keys, key pools and sign-ins by provider
starlings auth add PROVIDER [--label LABEL] [--key-stdin]
starlings auth remove PROVIDER [LABEL|--all]
starlings auth priority PROVIDER LABEL POSITION
starlings auth refresh NAME
```

## Flows

- **Authorization code with PKCE** (RFC 7636) over a loopback redirect
  (RFC 8252): the browser opens the provider's page and returns to
  `http://127.0.0.1:PORT/callback`. `--no-browser` (or `[auth] open_browser =
  false`) prints the address instead.
- **Device flow** (RFC 8628, `--device`): a code is typed on another device;
  useful on a server without a browser.
- **Key exchange**: a PKCE sign-in whose result is an API key (OpenRouter).
  The key is stored as the provider's key. Its callback address carries a
  random nonce in place of the `state` parameter.

The loopback listener accepts only a return to its own path that carries the
sign-in's `state` (or nonce). Any other request gets a 404 and the sign-in
keeps waiting, so another page or program on the machine can neither end it
nor substitute its own code.

An access token is refreshed with its refresh token `[auth]
refresh_margin_secs` (300) before it expires, when a session starts, and
saved again. `starlings auth refresh NAME` refreshes it at once. A sign-in is
used only when no API key is configured for the provider: a key in the
configuration, the environment or the credential store always wins.

## Built-in sign-ins

| Name | Provider | Flow | Needs |
|---|---|---|---|
| `openrouter` | `openrouter` | key exchange | nothing |
| `huggingface` | `huggingface` | PKCE or device | an OAuth app's `client_id` |
| `google` | `vertex` | PKCE or device | an OAuth client's `client_id` (and `client_secret_env` for a desktop client) |
| `anthropic` | `anthropic` | PKCE | subscription switch and a `client_id` |
| `openai-codex` | `openai-codex` | PKCE | subscription switch and a `client_id` |
| `xai` | `xai` | device (PKCE also set up) | subscription switch and a `client_id` |
| `qwen-oauth` | `qwen-oauth` | device bound with PKCE | subscription switch and a `client_id` |
| `nous` | `nous` | device | subscription switch and a `client_id` |
| `minimax` | `minimax` | user code bound with PKCE | subscription switch and a `client_id` |

Every entry has its endpoints (the xAI, Google and Hugging Face ones are the
addresses their OpenID discovery documents publish). Starlings ships no OAuth
client id: each provider issues one to the application that registers with it,
and it is set as `client_id` under `[auth.providers.NAME]`. These are the
registrations a deployment needs before the matching sign-in works:

| Sign-in | Where the client id comes from | Redirect to register |
|---|---|---|
| `huggingface` | an OAuth app in the Hugging Face account settings (scopes `openid`, `inference-api`) | `http://localhost:PORT/callback`, with `redirect_port = PORT` |
| `google` | an OAuth client of type "Desktop app" in a Google Cloud project (scope `cloud-platform`) | none (loopback is allowed for desktop clients) |
| `anthropic` | Anthropic, for an application allowed to use Claude accounts | as Anthropic registers it |
| `openai-codex` | OpenAI, for an application allowed to use ChatGPT accounts | as OpenAI registers it |
| `xai` | xAI, for an application allowed to use xAI accounts | none (device flow) |
| `qwen-oauth` | Qwen (Alibaba), for its Qwen Portal | none (device flow) |
| `nous` | Nous Research, for its Nous Portal | none (device flow) |
| `minimax` | MiniMax, for its account sign-in | none (user-code flow) |

`/login NAME [--device]` in a conversation starts the same sign-in: the
address or code is shown at once, the flow finishes in the background, and
`/login` shows how it ended.

Any other OAuth server is added as `[auth.providers.NAME]`, and the same
table completes or replaces a built-in entry:

```toml
[auth.providers.huggingface]
client_id = "your-oauth-app-id"

[auth.providers.corp]
provider = "corp-gateway"          # the llm_provider the token is for
flow = "pkce"                      # or "device", "user_code"
client_id = "starlings"
authorize_url = "https://sso.example.com/authorize"
token_url = "https://sso.example.com/token"
device_url = "https://sso.example.com/device"
scopes = ["openid", "inference"]
redirect_port = 8123               # when the app registered a fixed port
device_pkce = false                # bind the device flow with PKCE
```

## Subscription accounts (off by default)

Signing in with a consumer subscription account (a ChatGPT, Claude, xAI,
Qwen, Nous Portal or MiniMax account) is a separate switch:

```toml
[auth]
subscription_sign_in = false   # the default
adopt_external_logins = false  # the default; also needs subscription_sign_in
```

These entries exist (`anthropic`, `openai-codex`, `xai`, `qwen-oauth`,
`nous`, `minimax`), but they are refused while `subscription_sign_in` is
false, and they carry no client id: one has to be configured under
`[auth.providers.NAME]`. A provider's terms may not allow its subscription to
be used from a third-party client; whether to turn this on is the operator's
decision, made with those terms in hand. This path is built and covered by
tests against local mock servers only. It has not been enabled or tested
against the real services.

With both switches on, `adopt_external_logins` also uses a sign-in another
agent tool left on this machine (`~/.claude/.credentials.json`,
`~/.codex/auth.json`). Those files are read, never written: the tool that
owns a sign-in refreshes it.

A ChatGPT sign-in serves `llm_provider = "openai-codex"`, which uses the
Responses API of that account's backend.

## Key pools

`starlings auth add PROVIDER` stores a key. When the provider already has
one, the new key joins its pool, under a label. Pooled keys are tried after
the configured key and the variables of `[provider] api_key_envs`, in the
order `starlings auth priority` sets, and picked by `[provider]
pool_strategy` (`fill_first`, `round_robin`, `random`, `least_used`). See
"Credential pools" in `docs/PROVIDERS.md`.
