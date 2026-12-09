---
name: systemd-service
description: Write a systemd unit that starts reliably, restarts sanely, runs unprivileged and logs to journal.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Systemd service

Run a program as a managed service with a unit file that states its dependencies, its restart behaviour and the least privilege it needs.

## Procedure

1. Learn what is to be run: the exact command and arguments, the working directory, the user it should run as, the files and ports it needs, and whether it stays in the foreground. Read the program's own documentation or the project's guides (AGENTS.md, README) for a recommended unit.
2. Check the environment with `run_command`: the systemd version, since newer directives are ignored with a warning on older versions, and whether a unit of the same name already exists.
3. Decide system service or user service. A user service needs no root and suits per-user tools; a system service suits daemons that start at boot.
4. Draft the unit with `write_file` in the project or a scratch directory first, not straight into the system location:
   - the unit section with a description and ordering and requirement dependencies, using the network-online target only when the program needs a configured network at start;
   - the service section with the type that matches how the program signals readiness, an absolute path in the start command, the user and group, and the working directory;
   - the install section with the target that should pull the service in.
5. Set restart behaviour: restart on failure with a delay of a few seconds, and a start-rate limit so that a crash loop stops and is reported instead of spinning.
6. Supply configuration through an environment file readable only by the service user. Keep credentials out of the unit file itself, which any local user can read.
7. Add sandboxing that the program tolerates: no new privileges, a private temporary directory, a read-only view of the system directories, protected home directories, and explicit writable paths for its data.
8. Leave logging to standard output and standard error, so the journal collects it. Do not make the program fork into the background or write its own process-identifier file unless it has no foreground mode.
9. Verify the draft with the unit-verification command through `run_command` and fix every warning.
10. Install and start it only with the user's approval through `ask_user`, because this changes the machine: copy the unit to the proper unit directory, reload the manager's configuration, then enable and start the service.
11. Confirm the result: the status shows it active, the journal shows a clean start, the port or socket answers, and a deliberate kill of the main process leads to an automatic restart. Run the security-analysis command for the unit and report its exposure score.

## Pitfalls

- Do not run the service as root for convenience — a dedicated user limits what a compromise can reach.
- Do not use a shell wrapper as the start command without `exec` — the manager then tracks the shell, not the program, and signals miss it.
- Do not set unconditional restart with no rate limit — a broken configuration then restarts forever and floods the journal.
- Do not edit a packaged unit in place — use a drop-in override, because a package upgrade replaces the original.
- Remember to reload the manager after changing a unit — otherwise the old definition keeps running and the edit seems to have no effect.
- Do not put secrets in the unit or on the command line — both are visible to other local users.
