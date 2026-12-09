---
name: mcp-server-authoring
description: Build a Model Context Protocol server with well-described tools, validated inputs and tests.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_file, write_file, run_command]
---

# MCP server authoring

Create a Model Context Protocol server whose tools an agent can use correctly from their descriptions alone, and that is safe to connect.

## Procedure

1. Write down what the server is for and list its tools. Each tool does one thing; mark each as read-only or state-changing.
2. Read the project's convention files (AGENTS.md, CLAUDE.md, CONTRIBUTING.md) and choose the official protocol SDK for the project's language. Read the current specification and SDK documentation with `web_fetch`.
3. Choose the transport: standard input and output for a local process, streamable HTTP for a remote service. A remote server needs authentication from the start.
4. Define each tool: a verb-first name, a description that says what it does, when to use it and what it returns, and an input schema with types, required fields, limits and a description per field.
5. Create the server with `create_file`. Validate every input against its schema, and treat arguments as untrusted: restrict paths to allowed roots, never build shell commands or queries by joining strings.
6. Return results that are small and structured. Page or truncate large output and say that it was truncated.
7. Return failures as tool errors with a message that says what was wrong and how to correct the call. Do not crash the process.
8. On the standard input and output transport, write logs only to standard error.
9. Read secrets from the environment or the client's configuration. Never accept them as tool arguments or print them.
10. Write tests with `write_file`: one per tool for a valid call, an invalid call and an upstream failure. Run them with `run_command`.
11. Run the server and exercise it with a protocol inspector or a small client script: initialize, list tools, call each tool.
12. Document how to start it, the configuration it needs and what each tool can change.

## Pitfalls

- Never write anything but protocol messages to standard output on that transport — one stray print corrupts the stream and the client disconnects.
- Write descriptions for a reader with no other context — the description is all the calling model knows about the tool.
- Do not expose a general "run anything" tool — narrow tools limit what a confused or manipulated agent can do.
- Mark state-changing tools clearly and keep them separate from read-only ones — clients decide approval from that.
- Do not return secrets or whole large files in results — tool output enters the model's context and logs.
- Pin the protocol and SDK versions — behaviour differs between revisions.
