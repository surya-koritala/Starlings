---
name: mcp-server-debugging
description: Diagnose a Model Context Protocol server that fails to start, connect, list tools or answer.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, edit_file]
---

# MCP server debugging

Find why a Model Context Protocol server does not work with a client, by testing each stage of the connection in order.

## Procedure

1. Record the symptom exactly: the server does not start, the client cannot connect, tools are missing, a call fails, or a call hangs. Copy the client's error text.
2. Read the client's server configuration with `read_file`: the command, arguments, working directory, environment variables, URL and headers.
3. Run the configured command by hand with `run_command`, with the same environment and a short timeout. A server that exits at once or prints an error has a start problem: check the executable path, the runtime version, missing dependencies and missing environment variables.
4. Check standard output for anything that is not a protocol message, such as banners, logs or warnings. On the standard input and output transport that alone breaks the connection.
5. Send an initialize request by hand or with a protocol inspector and read the reply. Compare the protocol version and the capabilities with what the client expects.
6. List the tools. If one is missing, look for a registration error in the server's standard error, and validate each tool's input schema as JSON Schema.
7. Call the failing tool directly with the same arguments. Separate three cases: the arguments fail validation, the handler throws, or the upstream service fails.
8. For a hang, check for a handler awaiting something that never answers, a blocked event loop, output buffering that is never flushed, and the client's timeout.
9. For a remote server, test the URL with `http_get`, then check authentication, headers, proxy and certificate errors.
10. Read the server's and the client's logs side by side around the failure time using `grep`.
11. Fix the cause with `edit_file`, rerun the stage that failed, then the full sequence from the client. Ask the user with `ask_user` before changing a shared or production server's configuration.

## Pitfalls

- Test the stages in order — a later stage cannot work when an earlier one is broken, and its error misleads.
- Reproduce outside the client first — it separates server faults from configuration faults.
- Do not print secrets from the environment while checking it — test for presence, not value.
- Remember the client starts the server with its own environment and directory — a command that works in a shell can fail there.
- Restart or reconnect after a change — many clients keep the old process and tool list.
- Change one thing between attempts — several changes at once hide which one mattered.
