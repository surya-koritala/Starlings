# macOS native process isolation

`IsolationLevel::Process` on macOS runs each command under a deny-by-default
Seatbelt profile, applied and policed by `starlings-sandbox-supervisor`
(`crates/kernel/src/process_sandbox/seatbelt.rs`). This page records why that
mechanism was chosen (issue #335), how it works, and what it does not do. The
backend contract shared with Linux and Windows is in [SANDBOX.md](SANDBOX.md).

## Design decision

Issue #335 allows two mechanisms: a Seatbelt profile (`sandbox_init` or
`sandbox-exec`), or App Sandbox entitlements where a signed bundle makes them
viable. A third, a per-agent virtual machine, needs its own decision. Seatbelt
was chosen.

| Option | Supported by Apple | Can express the contract | Can be proven on hosted CI |
|---|---|---|---|
| App Sandbox entitlements | Yes | **No** (measured, below) | Yes |
| Per-agent VM (Virtualization framework) | Yes | Yes | **No**: GitHub documents that nested virtualization is not supported on its arm64 macOS runners "due to the limitation of Apple's Virtualization Framework" |
| Seatbelt profile via `sandbox_init` | Deprecated; custom profiles not supported for third parties | Yes | Yes |

**App Sandbox cannot meet the contract.** The retained probe (#414, observations
below) showed, on both ARM64 and Intel: writes to the runtime temporary
directory outside the workspace are allowed, a child can leave its process
group, an undeclared program can be executed, and a 64 MiB address-space limit
is rejected. Entitlements are fixed when a bundle is signed: a per-agent
workspace grant needs a bundle re-signed for each workspace with
`temporary-exception` entitlements, and a sandboxed parent cannot hand a child
a narrower sandbox than its own.

**A per-agent VM** would be supported, but it needs a guest image and a new
product surface, and no hosted runner can run it, so no target proof could be
produced. It stays the option to revisit if Apple withdraws Seatbelt.

**Seatbelt expresses every control** the issue lists (table below) and is the
mechanism Apple's own developer tools use for the same job: Swift Package
Manager (swiftlang/swift-package-manager, `Sources/Basics/Sandbox.swift`)
builds a `(version 1)` `(deny default)` profile and runs package manifests and
plugins with `/usr/bin/sandbox-exec -p <profile>`. `sandbox_init` and
`sandbox-exec` ship on every current release; both were checked on macOS 26
hosted runners and on a macOS 27 (build 26A428) host.

**How the unsupported status is contained.** Starlings never trusts the
interface blindly. Before the first command, each supervisor runs a self-test
inside a fresh sandbox: a write outside the workspace must be refused, a
loopback connection and bind must be refused, a command must be unable to
signal the supervisor, and a command that detached itself must be found and
stopped. If
the interface is missing, rejects the profile, or stops enforcing any of these,
`run_command` fails with `process sandbox unavailable: ...` and nothing runs.
There is no unconfined fallback, on macOS or anywhere else.

## How it works

1. The kernel writes a profile for the command: the workspace (minus existing
   protected entries such as `.git` and `.env`) and a private per-command
   temporary directory are writable; the operating system, Apple's developer
   tools and `[sandbox] readonly_paths` are readable and executable; every
   other read, write and execution is denied. Only ancestors of those
   directories expose metadata.
2. It starts the supervisor with a fixed environment (`PATH`, `HOME` and
   `TMPDIR` set to the private directory, `LANG`), the workspace as working
   directory, its own process group, the control pipe on standard input, a
   status pipe on descriptor 3, and per-process limits: 1024 open files, no
   core files, the disk budget as the largest file, and a per-user
   `RLIMIT_NPROC` backstop against fork bombs.
3. The supervisor calls `sandbox_init` on itself, then starts the command in a
   new session with no standard input. The command and everything it creates
   share the supervisor's sandbox instance.
4. The profile lets only the supervisor's own executable (matched by
   `process-path`, and never executable inside the sandbox) list processes and
   signal members of the instance. A command may signal only itself and its
   own children. So the supervisor can find every member, including one that
   called `setsid` and was re-parented to launchd, by asking the kernel which
   processes it may signal; and no member can stop the supervisor.
5. Every 25 ms the supervisor checks the command, the control pipe, the number
   of members and their aggregate physical footprint. When the command exits,
   a limit is crossed, the control pipe closes (timeout, output overflow,
   cancellation, or the kernel's death) or `SIGTERM` arrives, it kills members
   until none is left and only then reports.
6. Cancellation blocks until that report arrives, so a cancelled call returns
   only after the sandbox is empty. At start-up a kernel stops supervisors
   whose kernel is gone (`reconcile_orphans`).

## The issue's controls

| Linux control | macOS mechanism |
|---|---|
| `--network none` | `(deny default)`: Seatbelt does not mediate creating a socket descriptor, but refuses (`EPERM`) every bind, listen, connect, send and receive on one, so name resolution fails too; Unix-domain connections are refused, unconnected socket pairs work |
| `--read-only` + workspace mount | writes allowed only below the workspace (minus protected entries) and the private temporary directory; symbolic links and `..` resolve to denied paths |
| `--cap-drop ALL`, `no-new-privileges` | runs as the service user; Seatbelt refuses to execute set-user-ID programs (`sudo`, `ps`) |
| `--pids-limit` | supervisor count of the instance's members; crossing it stops the command |
| `--memory` | supervisor sum of the members' physical footprint; crossing it stops the command |
| `--ulimit nofile` | `RLIMIT_NOFILE` 1024 per process |
| `--ipc none` | no Mach service lookup, no POSIX or System V IPC, no pseudo-terminals |
| fixed workdir, no caller environment, no stdin | same |
| 30 s timeout, 1 MiB per stream, strict UTF-8 | same constants as the other backends |
| container removal, crash reconciliation | supervisor sweep of the instance, die-with-kernel, start-up `reconcile_orphans` |

## Differences from the Linux backends

- Memory and process count are enforced by polling and termination, not by
  refusing the allocation or the `fork`: a command may briefly exceed a limit
  (by what it allocates or forks within 25 ms) before it is stopped, and the
  call fails with `the sandbox memory limit of N was exceeded`. The
  `RLIMIT_NPROC` backstop counts all of the user's processes.
- Network allow lists and per-call escalations are refused on macOS: the
  command has no network at all.
- `/tmp` is not writable (macOS cannot remap it); `TMPDIR` points at the
  private per-command directory, removed afterwards.
- The host name, the process table and other users' files are hidden; the
  names of the workspace's ancestor directories are not.
- Hooks and MCP stdio servers still run only on Linux.
- If something outside Starlings kills the supervisor with `SIGKILL`, members
  it had not stopped stay confined by the profile but are no longer tracked.

## Evidence

`crates/kernel/tests/process_sandbox_native.rs` runs every check above on
GitHub's hosted macOS runners (`macos-26` ARM64 and `macos-26-intel`) in the
`Native process sandbox escape tests` CI job, with the backend required. The
job writes `target/qualification/macos-process-sandbox.json` naming the exact
clean commit and `production_claim_allowed: false`; the production decision
remains with #127.

## Earlier App Sandbox observations (#414)

The [native ARM64 and Intel CI probe](https://github.com/surya-koritala/starlings/actions/runs/37806264875)
ran clean source `bc9a7840f28350f63f944c0309978f0635fa1b77` on macOS 26.6.2
ARM64 and macOS 26.6.1 Intel with a documented-entitlement app bundle and an
ad-hoc fixture signature. Both architectures produced:

| Tested control | App Sandbox observation |
|---|---|
| Private workspace read/write | Allowed |
| Controlled outside public/private file reads and outside writes | Denied with `EPERM` |
| Symlink and `..` reads of those outside fixtures | Denied with `EPERM` |
| Controlled loopback connection | Denied with `EPERM`; listener accepted no connection |
| TCP socket descriptor creation (`AF_INET`/`SOCK_STREAM`) | Allowed |
| Runtime temporary-file write outside the workspace | Allowed |
| Fork followed by `setsid` | Allowed; the child can leave the original process group |
| Undeclared `/usr/bin/true` execution | Allowed |
| Requested `RLIMIT_AS` of 64 MiB | Rejected with `EINVAL` |
| File-descriptor limit of 16 | Enforced with `EMFILE` |
| `RLIMIT_NPROC` zero | Fork denied; a real-UID count, not an agent boundary |

The Seatbelt backend closes three of these gaps (temporary writes outside the
workspace are denied; a detached child is still a member of the instance and
is stopped; execution is limited to the system, developer tools, operator
paths and the workspace) and replaces the two unusable resource limits with
the supervisor's aggregate checks. Creating a socket descriptor stays possible,
as with App Sandbox, but every bind, listen, connect, send and receive on it is
refused. `scripts/macos_app_sandbox_probe.py` and its
workflow are kept as the record of these observations.
