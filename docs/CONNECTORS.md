# Connectors

A connector is a hosted service that runs a remote MCP server you sign in to
with your account there. A connected account is an ordinary MCP server entry
(`[[mcp.servers]]` with `connector = "<app>"`), so its tools are confined,
offered and approved like any other MCP server's (docs/MCP.md).

```bash
starlings connectors list                     # every connector and your accounts (--json)
starlings connectors connect linear           # adds the account and signs in in the browser
starlings connectors connect linear --alias work --device   # a second account, device code
starlings connectors connect github --token-stdin < token.txt
starlings connectors accounts                 # your accounts and whether each is signed in
starlings connectors connect linear --reconnect             # repair one that stopped working
starlings connectors rename linear work --to job
starlings connectors disconnect linear --alias job --yes
```

An account is named `<app>` or, with `--alias NAME`, `<app>-<NAME>`, so one
service can have several accounts. `connect` takes the sign-in options of
`starlings mcp login`: `--no-browser` prints the link, `--paste` reads the
redirect address pasted from a browser on another machine, and `--device`
uses a device code. `--reconnect` signs in again only when the account is
not signed in (or with `--force`). `rename` moves the stored sign-in with
the account; `disconnect` removes the entry and its sign-in and asks first
(`--yes` without a terminal).

## Catalog

Every connector needs an account with its service.

| App | Service | Sign-in |
|---|---|---|
| `asana` | Asana tasks and projects | OAuth (HTTP+SSE) |
| `atlassian` | Jira issues and Confluence pages | OAuth (HTTP+SSE) |
| `cloudflare` | Cloudflare Workers, storage and settings | OAuth |
| `github` | GitHub repositories, issues and pull requests | token in `GITHUB_PERSONAL_ACCESS_TOKEN` |
| `huggingface` | Hugging Face models, datasets and Spaces | OAuth |
| `intercom` | Intercom conversations and contacts | OAuth |
| `linear` | Linear issues and projects | OAuth |
| `notion` | Notion pages and databases | OAuth |
| `paypal` | PayPal invoices and transactions | OAuth |
| `sentry` | Sentry issues and events | OAuth |
| `square` | Square payments, orders and catalog | OAuth (HTTP+SSE) |
| `stripe` | Stripe payments and customers | OAuth |
| `supabase` | Supabase projects, databases and functions | OAuth |
| `vercel` | Vercel projects and deployments | OAuth |
| `webflow` | Webflow sites and CMS collections | OAuth (HTTP+SSE) |

OAuth sign-in registers Starlings with the service's authorization server
when the server allows it; the entry's `[mcp.servers.oauth]` takes a
`client_id` for services that need one registered by hand.

## From a conversation

Two tools do the same from a chat:

- `list_connections` (read-only) lists the catalog and the accounts.
- `manage_connections` connects, reconnects, renames or disconnects an
  account. It always asks the user to approve. Connecting returns a sign-in
  link for the user to open on the machine running Starlings; the account's
  tools appear once they approve it there. A token connector answers with
  how to give it the token.

The tools write the configuration file the running process was started
with, and the running MCP servers are reconciled at once.
