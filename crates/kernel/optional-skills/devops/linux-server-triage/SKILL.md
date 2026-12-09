---
name: linux-server-triage
description: Triage a slow or failing Linux server with read-only checks of load, memory, disk and services.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [run_command]
---

# Linux server triage

Find which resource or service is in trouble on a Linux machine with a fixed sequence of read-only checks, before changing anything.

## Procedure

1. Confirm the machine and the symptom: print the host name with `run_command` and check with the user that it is the intended server. Write down what is slow or failing and since when.
2. Look at the whole machine first: uptime and load averages against the number of processors, and when the machine last booted.
3. Check for errors the kernel already reported: the recent kernel log for out-of-memory kills, disk or filesystem errors and hardware faults, and the list of failed service units.
4. Check processor use: the top consumers, and the split between user, system, input-output wait and steal time. High wait points at storage; high steal points at the virtualisation host.
5. Check memory: used, available and swap in use, and whether the machine is actively swapping. Available memory matters, not free memory, since the page cache is reclaimable.
6. Check storage:
   - space used per filesystem, and inodes used per filesystem, since either can be full;
   - the largest directories under a full filesystem;
   - files deleted but still held open by a process, which occupy space that directory listings do not show;
   - per-device utilisation and wait times.
7. Check the network: listening ports and the processes that own them, interface errors and drops, name resolution of a known host, and reachability of the dependencies the service needs.
8. Check the affected service itself: its status and recent restarts in the service manager, its journal around the time the symptom began, and its limits on open files and processes.
9. Check what changed: recent package installs and upgrades, recent logins, scheduled jobs that ran near the start time, and modification times of the service's configuration.
10. State the finding as one sentence with the command output that supports it, and say what was checked and found normal.
11. Propose the remedy and wait. Restarting or stopping a service, killing a process, deleting files, changing configuration or rebooting each needs the user's approval for the exact command through `ask_user`.

## Pitfalls

- Do not restart first — a restart destroys the process state and often the evidence, and the problem returns unexplained.
- Do not read free memory as the measure of pressure — Linux fills spare memory with cache by design.
- Do not judge load average alone — compare it with the processor count and with input-output wait.
- Never delete files to free space without asking — the large file may be a database or the only copy of a log.
- Do not run heavy diagnostics on a struggling machine — a full-disk scan or a trace can finish it off.
- Do not print environment variables or configuration that hold credentials into the transcript — mask them.
- Prefer non-interactive, bounded commands — an interactive monitor or an unbounded follow never returns.
