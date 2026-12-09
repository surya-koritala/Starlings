---
name: server-hardening-checklist
description: Check a Linux server against a hardening baseline read-only and report gaps with exact remedies.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command, write_file]
---

# Server hardening checklist

Compare a Linux server's configuration with a hardening baseline using read-only checks, and report each gap with the exact change that would close it.

## Procedure

1. Confirm authorisation and target. Ask the user with `ask_user` to confirm that they administer the server and want it assessed, then print the host name and the distribution release with `run_command`. Use the organisation's own baseline when its guides name one; otherwise use the checks below.
2. Check updates: the distribution release is still supported, pending security updates are listed, automatic security updates are configured, and whether a reboot is pending for a kernel update.
3. Check accounts: accounts with user identifier zero other than root, accounts with empty passwords, accounts with a login shell that should not have one, members of the administrative groups, and the rules that grant privilege escalation without a password.
4. Check remote login through the effective configuration of the secure-shell daemon, not only the file: direct root login disabled, password authentication disabled in favour of keys, weak protocol options absent, and an idle timeout. List the authorised keys per account for the user to recognise.
5. Check the network surface: every listening socket with its owning process and bind address. Each listener should be needed, and bound to the loopback or an internal address unless it is meant to be public.
6. Check the firewall: one is active, the default inbound policy is to deny, and the allowed ports match the listeners that are meant to be public.
7. Check the filesystem:
   - world-writable files and directories outside the temporary locations;
   - files with set-user or set-group bits beyond the distribution's defaults;
   - permissions on the password hash file, the secure-shell host keys, scheduled-job directories and service environment files;
   - mount options on temporary and removable filesystems.
8. Check services: the enabled units against what the server is for, services running as root that need not be, and the state of the mandatory access control system.
9. Check kernel and logging settings: network parameters such as source routing, redirects and reverse-path filtering, address-space randomisation, the audit or journal service running, log retention, forwarding to another host, and time synchronisation.
10. Check brute-force protection and secrets hygiene: a lockout or rate-limit mechanism on login, and no credentials in shell history files, world-readable configuration or the process list. Report locations only, never values.
11. Write the report with `write_file`: each check with pass, fail or not applicable, the evidence, the risk, and the exact remediation command or configuration line. Apply nothing yourself. Any change needs the user's approval for the exact command through `ask_user`, and changes to remote login or the firewall must be tested from a second open connection before the first is closed.

## Pitfalls

- Never assess or scan a server without the administrator's confirmation — unauthorised probing is an offence in many places.
- Do not change remote-login or firewall settings over the only connection — one mistake locks everyone out of the machine.
- Do not apply a whole hardening script in one go — one setting that breaks the workload hides among fifty that do not.
- Do not report a setting from the configuration file alone — includes, drop-ins and defaults mean the effective value can differ.
- Do not disable a service because its name is unfamiliar — find out what depends on it first.
- Never copy password hashes, private keys or tokens into the report — state where they are and what is wrong with their protection.
- Do not present a passed checklist as "secure" — a baseline covers known settings, not the application, its credentials or its users.
