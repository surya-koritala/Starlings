---
name: docker-compose-stack
description: Define a multi-service local stack with health checks, volumes and secrets kept out of the file.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Docker Compose stack

Describe an application and the services it depends on in one compose file that starts in the right order and keeps its data and secrets safe.

## Procedure

1. List the services the application needs (database, cache, queue, the application itself, workers) from its configuration and guides (AGENTS.md, CONTRIBUTING.md, README). Use `glob` to find an existing compose file and extend it rather than writing a second one.
2. Check the installed compose version with `run_command` and write to the current file format. Do not add the obsolete top-level version key when the installed tool no longer needs it.
3. Write one service entry per process with `write_file`. Pin each image to a specific version tag. Build the application service from the project's own image definition.
4. Give every stateful service a named volume for its data directory. Use bind mounts only for source code in development, and mount configuration files read-only.
5. Add a health check to each dependency using its own readiness command, and make dependents wait for the healthy condition. Starting order alone does not mean a database accepts connections.
6. Keep configuration out of the file:
   - reference variables from an environment file that is listed in the ignore file;
   - commit an example environment file with every variable name and no real values;
   - use the compose secrets mechanism for credentials where the services support reading them from files.
7. Publish only the ports a person needs from the host, and bind them to the loopback address. Services reach each other by service name on the stack's own network and need no published port.
8. Set a restart policy and resource limits appropriate to the use, and a fixed project name so volumes and networks have predictable names.
9. Validate the file with the compose configuration command through `run_command`, which also prints the merged result with variables filled in. Check that output for mistakes, without pasting secret values into the report.
10. Start the stack, wait until every service reports healthy, and run one real check of the application against its dependencies. Read the logs of any service that restarts.
11. Stop the stack. Removing volumes deletes the data in them, so confirm with `ask_user` before any command that removes volumes or prunes resources.

## Pitfalls

- Never commit an environment file holding real credentials — commit the example file only.
- Do not publish a database port on all interfaces — on a machine with a public address it becomes reachable from the internet.
- Do not rely on start order for readiness — without a health condition the application races the database and fails intermittently.
- Do not store database data in the container's writable layer — it is lost when the container is recreated.
- Do not reuse a development compose file for production as it stands — bind-mounted source, debug settings and default passwords travel with it.
- Never run a prune or volume-removal command without asking — it also deletes data belonging to other projects on the machine.
