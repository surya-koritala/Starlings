# Command sandbox

> This page describes guarded security mode. In open mode, the default of the
> CLI, desktop app, gateway and jobs, commands run on the host without this
> sandbox; see [SECURITY_MODES.md](SECURITY_MODES.md).

How Starlings confines the commands an agent runs (`run_command` and the
command-template tools), per platform, and what is and is not enforced. The
qualified isolation contract for untrusted agents remains
[SANDBOX_QUALIFICATION.md](SANDBOX_QUALIFICATION.md); this page describes the
backends and is explicit about which one that contract covers.

Confinement comes from the operating system. Starlings never decides whether a
command is safe by reading the command string, never runs a command through an
implicit shell, and never falls back to unconfined execution: if a backend is
missing, the command is refused.

## Platform support

| Platform | Backend | `IsolationLevel` | Status |
|---|---|---|---|
| Linux | Process sandbox: bubblewrap namespaces + seccomp + egress proxy | `Process` | Implemented; the default where it passes its self-test. Escape-tested in `crates/kernel/tests/process_sandbox.rs`. Not yet part of the qualified contract and not independently reviewed (#127). |
| Linux | Rootless Docker, digest-pinned image | `Container` | Implemented and qualified (existing; see SANDBOX_QUALIFICATION.md). No network, no escalation. |
| macOS | Process sandbox: deny-by-default Seatbelt profile applied by `starlings-sandbox-supervisor` | `Process` | Implemented; the default where it passes its self-test (#335). Escape-tested on hosted macOS runners in `crates/kernel/tests/process_sandbox_native.rs`. Why Seatbelt: [MACOS_PROCESS_ISOLATION.md](MACOS_PROCESS_ISOLATION.md). |
| macOS | Docker Desktop, digest-pinned image | `Container` | Implemented: the same hardened `docker run` as on Linux, accepted when `docker info` reports Docker Desktop (its daemon is root only inside its own virtual machine, never on the Mac). **Not run** on a Mac in this change; the daemon check is unit-tested. |
| Any | SSH to an allow-listed host | `Remote` | Implemented; see [SSH run backend](#ssh-run-backend). Tested against a local sshd in a container (`scripts/ssh-backend-check.sh`). |
| Windows | Process sandbox: AppContainer per agent sandbox + Job Object per command | `Process` | Implemented; the default where it passes its self-test (#336). Escape-tested on hosted Windows runners in the same test file. `Container` is refused. |

With `Filesystem` isolation, the fallback where no backend works, no command
runs on any platform and the command tools are not offered to the model; only
the workspace-confined file tools and allow-listed HTTP work. `starlings
doctor` reports which isolation this machine gets and why.

**MCP servers.** A stdio MCP server configured under `[[mcp.servers]]` is
started only in this sandbox (as a long-lived service: `process_sandbox::spawn_service`),
with a private state directory at `/workspace` and network only through its
own egress allow-list. Where the sandbox is unavailable it is not started;
there is no unconfined fallback. See [MCP.md](MCP.md).

**Hooks.** Operator hooks ([HOOKS.md](HOOKS.md)) run in the Linux process
sandbox, with the workspace read-only and no network.

**Not covered.** Browser automation is not confined by this
sandbox either.

## Selecting the isolation

By default (`isolation = "auto"`) agents created without an explicit
`SandboxConfig` get process isolation wherever this platform's backend is
found and passes its self-test, and filesystem isolation everywhere else, so
commands run out of the box where they can and are never offered where they
cannot. The self-test starts in the background when the kernel is configured.
`"process"` asks for process isolation regardless (a command then fails with
`process sandbox unavailable: …` where the backend does not work, and the
command tools are not offered); `"filesystem"` never runs commands. On Linux
the backend is bubblewrap (`bwrap`):

```toml
[sandbox]
isolation = "auto"               # "auto" (default), "process", "filesystem", or a run backend:
                                 # "ssh", "docker", "apptainer" ("singularity"), "modal",
                                 # "daytona", "vercel", "device", "gateway", "plugin"
allowed_network_hosts = []       # empty: commands have no network
denied_network_hosts = []        # deny wins over every allow list
allowed_ports = []               # empty: 80 and 443
readonly_paths = []              # extra host directories, bound read-only
# bwrap_path = "/usr/bin/bwrap"  # default: searched on PATH
# forwarder_path = "/usr/libexec/starlings-sandbox-forwarder"
# workspace_root = "/data/workspaces"  # default: <data_dir>/workspaces

[sandbox.escalation]
writable_roots = []              # extra writable paths granted without approval
network_hosts = []               # extra hosts granted without approval
```

This applies to agents created without an explicit `SandboxConfig`. In-process
callers can also pass `IsolationLevel::Process` in a `SandboxConfig`. `bwrap`
is located and probed when a command runs; when it is absent, or the host
forbids unprivileged user namespaces, the command fails with
`process sandbox unavailable: …` and nothing is executed. `run_command` still
requires its own exact, single-use approval at the syscall gate, unless it
runs contained and the operator approves such commands (see
[Commands that need no person](#commands-that-need-no-person)).

The same setting selects the macOS and Windows backends below. On macOS the
supervisor is found at `sandbox.supervisor_path` (used as given, with no
fallback), else `STARLINGS_SANDBOX_SUPERVISOR`, else next to the running
executable; it is built with the kernel (`cargo build -p starlings-kernel
--bin starlings-sandbox-supervisor`). On both platforms the backend proves
itself once per kernel process with a self-test, and refuses every command
with `process sandbox unavailable: …` when it cannot.

## SSH run backend

With `isolation = "ssh"`, the commands of agents created without an explicit
`SandboxConfig` run on another machine over SSH, as the operator:

```toml
[sandbox]
isolation = "ssh"

[sandbox.ssh]
host = "build.example.com"
allowed_hosts = ["build.example.com"]          # host must be listed here
user = "agent"                                 # default: your user name
port = 22
identity_file = "/home/me/.ssh/id_ed25519"     # absolute; default: ssh's identities
known_hosts_file = "/home/me/.ssh/known_hosts" # absolute; default: ssh's
remote_dir = "~/work"                          # where commands start; cwd is relative to it
timeout_secs = 120
# ssh_path = "/usr/bin/ssh"
```

Every `run_command` still passes the syscall gate in full (declaration,
capability, MAC, hooks) and needs its own exact, single-use approval: a remote
command is never "contained", so it is never approved without a person.
`ssh` runs with `BatchMode=yes`, `StrictHostKeyChecking=yes` (the host key
must already be in `known_hosts`), `-F none` (your `ssh_config`, its
`ProxyCommand`s and aliases are not read), no agent, X11 or port forwarding,
an empty environment apart from `PATH` and `HOME`, and every word of the
command single-quoted for the remote shell, so arguments reach the program
unchanged. One connection is reused for 60 seconds (`ControlMaster`, socket in
a private `/tmp/starlings-ssh-<uid>` directory). Output is capped at 1 MiB per
stream; a command that runs past `timeout_secs` is killed. A host that is not
in `allowed_hosts`, or settings that do not validate, leave the agent with
filesystem isolation: commands are refused. `starlings doctor` reports which.

What it isolates: the command runs on the remote host, not on this machine,
so it cannot read or change local files, local processes or the local
network. What it does not: on the remote host the command has every right of
the remote user (its files, its network, its credentials), with no
namespace, seccomp, Seatbelt or egress filter; isolate that account or host
yourself (a dedicated user, a throwaway VM or container). File tools keep
working on the local workspace, which is synced with `remote_dir` around each
command (see [Run backends](#run-backends)); background commands, `pty` and
`process_input` work as on every run backend. Per-call escalations are not
available: they belong to the local process sandbox.

Measured on the build box against an Alpine sshd in a container on the same
machine (`scripts/ssh-backend-check.sh`): from the gate's decision to the
command's output, 201 ms for the first command (connection set-up) and 7 to
8 ms for the next ones over the shared connection.

## Run backends

Every isolation value other than `auto`, `process` and `filesystem` names a
run backend: a place commands run other than the local process sandbox. Pick
one in the configuration, or for one run with `starlings --backend NAME`
(`--backend process` goes back to the local sandbox). All backends share one
interface, so they all have the same behaviour:

- **File sync.** Before each command, local workspace files that changed are
  sent to the backend's workspace; after it, files the command created,
  changed or deleted are brought back. File tools (`read_file`, `write_file`,
  `apply_patch`, ...) and commands therefore see the same files. The first
  sync never overwrites a local file. Backends that bind-mount the workspace
  (Docker, Apptainer) need no sync.
- **Background commands.** `run_command` with `background` returns a
  `process_id`; `process_list` shows status and output, `process_kill` stops
  it with everything it started, and the agent is told when it ends by itself.
- **Terminals.** `pty: true` runs a command under a pseudo-terminal;
  `process_input` types into a background one (a REPL, a prompt).
- **sudo.** With `[sandbox.sudo] password_env`, a `sudo` command run without
  `pty` is done in two steps: `sudo -S -v` validates the password, which is
  written to that command's standard input alone and then closed, and the
  command itself runs as `sudo -n ...` with empty standard input. The password
  never appears on a command line, in a file, in an environment variable or
  on the input of the agent's command. `sudo` options that choose their own
  authentication (`-S`, `-A`, `-k`, `-K`, `-n`, `-p`) are refused. When the
  account had no credentials cached before, `sudo -k` runs afterwards unless
  `keep_cache = true`. Backends that stage input in a file (Modal, Daytona,
  Vercel, plugins) do not get the password. A result whose output shows `sudo`
  could not get a password carries a `note` saying what to do.
- **Gate.** Every command still passes the syscall gate; a remote command is
  never "contained", so where approvals apply it is approved like any other.

```toml
[sandbox.remote]                 # shared by every run backend
sync = true
sync_exclude = [".git", "node_modules", "target", ".venv", "__pycache__"]
sync_max_bytes = 268435456       # per direction per command; the rest waits
sync_modes = false               # take the backend's executable bit for fetched files
env_passthrough = []             # variables of this process passed to commands
env = {}                         # variables set for commands
timeout_secs = 0                 # per command; 0 = no limit
notify_on_exit = true            # tell the agent when a background command ends

[sandbox.sudo]
# password_env = "STARLINGS_SUDO_PASSWORD"
keep_cache = false               # true: leave sudo's cached credentials in place
```

A backend is another machine, so what comes back from it is checked on this
side whatever the security mode: a fetched path must be relative, without
`..`, control characters, `.git`, Starlings' own state or an excluded name in
any component; links in the local workspace are never followed; and fetched
files keep their local mode unless `sync_modes` is on.

### Credentials without the key: the egress proxy

```toml
[sandbox.egress]
listen = "127.0.0.1:0"           # "0.0.0.0:0" with advertise_host for a container
# advertise_host = "host.docker.internal"

[sandbox.egress.routes.github]
upstream = "https://api.github.com"
header = "Authorization"
value_env = "GITHUB_TOKEN"       # read here; never sent to the backend
prefix = "Bearer "
```

With routes, each run-backend session starts a small proxy on this machine
and every command gets `STARLINGS_EGRESS_GITHUB=http://HOST:PORT/KEY/github`.
A request to that address plus a path goes to the upstream over HTTPS with
the header added; a credential header the command sent is dropped. The key in
the address is random per session, so other programs cannot use the route.
A Docker container on another network reaches the proxy with
`run_args = ["--add-host", "host.docker.internal:host-gateway"]` and
`advertise_host = "host.docker.internal"`; a remote host needs the proxy's
address reachable (an SSH tunnel, a private network).

### Docker

```toml
[sandbox]
isolation = "docker"

[sandbox.docker]
image = "debian:stable-slim"
persistent = false               # true: keep the container and reuse it next time
network = "bridge"               # "none", "host", or a network name
# memory_mb = 4096
# cpus = 2
# pids_limit = 512
env_passthrough = []
env = {}
volumes = []                     # extra "host:container[:ro]" binds
run_args = []                    # extra `docker run` arguments
# docker_path = "/usr/local/bin/docker"
```

One container is started per agent sandbox, as your user (`--user` with your
uid and gid), with the workspace bind-mounted at `/workspace` and `.git`,
`.env`, `.starlings` and the workspace markers bound read-only over it, as in
the local process sandbox, and removed when the sandbox ends (kept with `persistent`). It
uses the `docker` command, so it works wherever Docker does: Linux, Docker
Desktop on macOS and Windows, Podman with its Docker command, or a remote
engine through `DOCKER_HOST`.

### Apptainer (Singularity)

```toml
[sandbox]
isolation = "apptainer"          # or "singularity"

[sandbox.apptainer]
image = "docker://debian:stable-slim"   # or a .sif file
contain = true                   # --containall: own home, /tmp, PID and IPC
binds = []                       # extra "src:dest[:ro]"
start_args = []                  # e.g. ["--nv"] for GPUs
```

One instance per agent sandbox, with the workspace bound and the same entries
(`.git`, `.env`, `.starlings`, markers) bound read-only; `apptainer` is
used, else `singularity`.

### Modal, Daytona, Vercel

```toml
[sandbox.modal]                  # isolation = "modal"; needs Python with `modal`,
                                 # or managed = true (below)
image = "debian:stable-slim"
app = "starlings"
# cpus = 2
# memory_mb = 4096
timeout_minutes = 60
# sandbox_id = "sb-..."          # use an existing sandbox; it is never terminated
python = "python3"
token_id_env = "MODAL_TOKEN_ID"  # else your `modal token new` login
token_secret_env = "MODAL_TOKEN_SECRET"
workspace = "/workspace"
managed = false                  # true: a managed sandbox gateway holds the Modal
                                 # account; no Python or Modal token here
# gateway_url = "https://..."     # the managed service (https)
gateway_token_env = "STARLINGS_MODAL_GATEWAY_TOKEN"
persistent = false               # managed: keep the sandbox's files at the end

[sandbox.daytona]                # isolation = "daytona"
api_url = "https://app.daytona.io/api"
api_key_env = "DAYTONA_API_KEY"
# image = "debian:stable-slim"   # or snapshot = "..."
# cpus = 2
# memory_gb = 4
# auto_stop_minutes = 30
persistent = false               # true: stop instead of delete at the end
workspace = "/home/daytona/workspace"

[sandbox.vercel]                 # isolation = "vercel"
api_url = "https://api.vercel.com"
token_env = "VERCEL_TOKEN"
# team_id = "team_..."
# project_id = "prj_..."
runtime = "node22"               # or "python3.13"
timeout_minutes = 45
workspace = "/vercel/sandbox"
```

A sandbox is created at the first command and ended with the agent's sandbox
(an existing `sandbox_id` is used and left running). Keys are read from the
named environment variables and sent only to `api_url`, which must be https.

### Another computer (`device`), an exec gateway, a driver program

`starlings device serve` on a computer lets an agent hosted elsewhere run its
commands there, as the user who started it, in `--dir`:

```sh
STARLINGS_DEVICE_TOKEN=... starlings device serve --listen 127.0.0.1:7878 --dir ~/project
```

```toml
[sandbox]
isolation = "device"

[sandbox.device]                 # [sandbox.gateway] has the same keys
url = "https://device.example.net"   # http only for this machine or with allow_http
token_env = "STARLINGS_DEVICE_TOKEN"
allow_http = false
```

`isolation = "gateway"` talks the same small HTTP protocol (documented in
`crates/kernel/src/run_backend/gateway.rs`) to any service that implements it.
`isolation = "plugin"` runs an operator-supplied driver program that speaks a
line-delimited JSON protocol on standard input and output (`open`, `run`,
`close`; see `crates/kernel/src/run_backend/plugin.rs`):

```toml
[sandbox.plugin]
name = "mine"
command = ["/usr/local/bin/my-backend-driver"]
env = {}
env_passthrough = []
options = {}                     # passed to the driver's `open`
workspace = "/work"
```

## Commands that need no person

`run_command` needs a person's approval for every call, except the commands
that run contained, which the operator approves by policy so that unattended
runs (`starlings -c`, `starlings flock run`, a server without a client that
answers) can build and test. This is on by default:

```toml
[sandbox.contained_commands]
approve = true                 # default: true; false asks for every command
workspaces = ["/srv/tasks"]    # operator-named workspaces, with everything below them
```

A `run_command` call is contained, and passes the gate's approval stage
without a person, when all of these hold:

- the agent's sandbox runs commands under process or container isolation;
- the sandbox reaches no network host (an empty allow list) and the call
  carries no escalation;
- the command runs in a private workspace (a managed workspace, a sub-agent's
  private copy, a verifier's copy of the workspace) or in one of
  `workspaces`.

Every other command still needs its approval, and a contained command still
passes every earlier stage of the gate (run mode, skill scope, capability,
MAC, hooks) and the cgroup limits after it. Its receipt records
`approval_source = "policy:contained_command"`. The isolation of agents
created from the default sandbox follows `isolation` alone (`approve` no
longer switches an explicit `"filesystem"` to process isolation). With
`approve` on, a sub-agent with a private copy and a verifier run their
commands in the process sandbox even when their parent's isolation runs none,
unless `isolation` is `"filesystem"`. The current
directory of `starlings` and `starlings -c` is contained only when it is in
`workspaces`: in an interactive session each of its commands asks for
approval, and a headless run is not offered `run_command` there.

## Where workspaces live

An agent created without an explicit `workspace_dir` gets a managed
workspace: a private (`0700`) directory named after a UUID in its kernel's
own root, which is a directory of the workspace base named after the store:

| Kernel | Managed workspace |
|---|---|
| Persistent store (`from_config`, `with_db_path`) | `<base>/store-<store id>/<uuid>` |
| In-memory (`AgentKernelImpl::new`) | `<temp>/starlings-workspaces/instance-<uuid>/<uuid>`; the `instance-` directory is removed when the kernel is dropped |

The base is `workspace_root`: a kernel started from a configuration file puts
it at `<data_dir>/workspaces` unless `[sandbox] workspace_root` names another
directory, so workspaces sit on the same durable volume as the database;
`with_db_path` uses `workspaces` beside the database file; a kernel with no
configured base uses `<system temporary directory>/starlings-workspaces`.
The store id is an opaque UUID assigned on first boot, while the kernel holds
the database lease, and kept owner-only beside the database in
`<database>.workspace-store` together with the canonical database path it was
assigned for. A copy or a move of the database (with that file) opens at
another path, so it is a different store and gets a fresh id and its own
directory. The same store at the same path always gets the same directory;
the exclusive database lease means one running kernel owns it at a time (one
holding nothing but its claim is removed when the kernel stops and recreated
on demand).

**Ownership manifests.** Each store directory has a private `.control`
directory beside the workspaces, out of reach of every agent's workspace
capability. `.control/store.json` claims the directory for one store id and
database; a kernel whose claim differs refuses to use or sweep it.
`.control/<uuid>.json` binds one workspace to its store id and agent. It is
written owner-only, synced with its directory and never through a symbolic
link, **before** the workspace directory is created, and removed when the
workspace is.

After a restart each agent is re-attached to the workspace recorded for it;
files written before the restart are still there. Stopping an agent removes
its workspace. At boot a kernel removes the workspaces **in its own directory
only** whose manifest binds them to its store and whose agent is not running
or paused (crash leftovers), and retires manifests whose workspace was never
created. A UUID-named directory without such a manifest is left in place.
Several stores may share a base (two databases in one directory, one
`workspace_root` configured for several data directories, every in-memory
kernel and test process sharing `TMPDIR`), so a kernel never sweeps the base,
another store's directory or another kernel's `instance-` directory (#429).
Ownership comes from the manifests and the store's agent rows; a
`.starlings-managed` file inside a workspace (written by earlier builds) is
never proof of ownership.

Rootless Docker containers are labelled with the store directory
(`starlings.owner=store-<id>`); a kernel's crash cleanup removes only
containers with its own label, never another runtime's.

**Workspaces from earlier builds.** Earlier builds put workspaces directly in
the base as `<base>/<uuid>`, in
`<system temporary directory>/starlings-workspaces/<uuid>`, or in a store
directory named `<installation_id>-<digest>` (the installation id from
`storage_meta` and 16 hex characters of the SHA-256 of the canonical database
path). A kernel keeps
using such a workspace while its store lists the agent as running or paused,
and removes it at boot or on stop once the agent has stopped or failed.
Anything else there is left in place, because it may belong to another store.
To reclaim that space, stop every Starlings runtime that uses the base, then
delete the UUID-named directories directly in it; leave the `store-<id>` and
`<installation_id>-<digest>` directories alone. An `instance-<uuid>` directory
left by a killed process, and the directory of a store whose database was
deleted, can be deleted once no runtime uses them. Do not run an older build
on the same base as a newer one: older builds still sweep UUID-named
directories in the base (never the per-store directories, whose names are not
UUIDs).

Workspace files are plain files: they are not covered by SQLCipher storage
encryption. Put `workspace_root` on an encrypted volume if that matters.

## What a command sees (Linux process sandbox)

- **Namespaces:** new user, PID, IPC, UTS, cgroup, mount, and network
  namespaces; `--die-with-parent`; `--new-session`; all capabilities dropped;
  `no_new_privs` set. When Starlings itself runs as root the command runs as
  uid/gid 65534 inside the sandbox.
- **Filesystem:** `/usr` (and `/bin`, `/sbin`, `/lib*`) read-only; from `/etc`
  only the dynamic-linker cache, `alternatives`, CA certificates, and
  `localtime`. There is no `/etc/passwd`, `/etc/shadow`, `/home`, `/root`,
  `/var`, or any other host path. `/proc` shows only the sandbox's processes,
  `/dev` is the minimal bubblewrap device set, `/tmp` is a private tmpfs, and
  the sandbox root is read-only. `readonly_paths` adds operator-chosen
  read-only directories.
- **Workspace:** the agent workspace is mounted read-write at `/workspace`,
  which is also the working directory.
- **Protected paths:** these top-level workspace entries are mounted
  read-only (`PROTECTED_WORKSPACE_PATHS` in `process_sandbox.rs`): `.git`,
  `.starlings`, `.ai-agent-os`, `.env`, `.starlings-managed`,
  `.aiagentos-managed`. An entry is protected when it exists as a real
  directory or file at launch; a symbolic link with one of those names is not
  followed. A command can create a protected name that does not exist yet; it
  is protected from the next command on. Nested repositories
  (`sub/.git`) are not protected.
- **Environment:** cleared. Only `PATH`, `HOME=/tmp`, `TMPDIR=/tmp`, `LANG`,
  and (with a network allow list) the proxy variables are set.
- **seccomp:** a default-allow filter (`seccomp.rs`) that returns `EPERM` for
  `ptrace`, `process_vm_readv/writev`, `mount`, `umount2`, `pivot_root`,
  `chroot`, the new mount API (`open_tree`, `move_mount`, `fsopen`,
  `fsconfig`, `fsmount`, `fspick`, `mount_setattr`), `open_by_handle_at`,
  `name_to_handle_at`, `unshare`, `setns`, `clone` with any namespace flag,
  `kexec_load`, `kexec_file_load`, `init_module`, `finit_module`,
  `delete_module`, `reboot`, `swapon`, `swapoff`, `acct`, `syslog`,
  `quotactl`, clock-setting calls, `bpf`, `perf_event_open`, `userfaultfd`,
  `keyctl`, `add_key`, and `request_key`. `clone3` and x32-ABI calls return
  `ENOSYS`; a foreign-architecture syscall kills the process. Supported
  architectures: x86-64, aarch64, riscv64.

## What a command sees (macOS)

Details and the design decision are in
[MACOS_PROCESS_ISOLATION.md](MACOS_PROCESS_ISOLATION.md).

- **Profile:** `(deny default)`. Readable and executable: `/usr`, `/bin`,
  `/sbin`, `/System`, `/Library/Apple`, Apple's developer tools, the time-zone
  and TLS-certificate files, `readonly_paths`, the workspace, and a private
  temporary directory. Writable: the workspace except existing protected
  entries (`PROTECTED_WORKSPACE_PATHS`, same rule as Linux), the private
  temporary directory, and `/dev/null`-style devices. Nothing in any user's
  home, `/tmp`, `/var/folders`, or another agent's workspace.
- **No network:** a socket descriptor can be created (Seatbelt does not
  mediate that), but every bind, listen, connect, send and receive on it is
  refused with `EPERM`, so name resolution fails too; Unix-domain connections
  are refused. No Mach service lookups, POSIX or System V IPC, or
  pseudo-terminals.
- **Processes:** set-user-ID programs cannot be executed. A command may signal
  itself and its own children only; it cannot see the host's processes, the
  host name, or other processes' arguments and environments.
- **Environment:** `PATH`, `HOME` and `TMPDIR` (the private directory), `LANG`.
- **Tree ownership:** the supervisor shares the command's sandbox instance and
  alone may signal its members, so it stops every process the command created,
  including one that left its session, when the command ends, times out,
  overflows its output, crosses a limit, is cancelled, or the kernel dies.

## What a command sees (Windows)

- **AppContainer:** each agent sandbox gets its own AppContainer profile
  (`starlings.<kernel pid>.<random>`) with a unique SID and no capability SIDs,
  created with its first command and deleted when the sandbox is destroyed.
  Without capabilities there is no network (loopback included). The container
  is granted the workspace and nothing else: inside it everything below the
  workspace is usable, the workspace directory itself cannot have entries
  deleted or renamed through it, and existing protected entries get a
  protected access list in which the container may only read (Windows does
  not apply deny entries to an AppContainer, so the inherited workspace grant
  is removed there instead); their original lists come back when the
  container is deleted. Because
  AppContainer processes run at low integrity, the workspace tree carries a
  low integrity label while the container exists and gets the default label
  back when it is deleted.
- **Job Object:** each command runs in a fresh job created suspended: no
  breakaway, at most `max_processes` (64) active processes, the memory budget
  per process and for the whole job, one processor's worth of CPU rate (hard
  cap), the timeout as a job CPU-time backstop, and UI restrictions (no
  clipboard, desktop switching, global atoms, foreign window handles, system
  parameters, display settings or logoff). The whole job is terminated when
  the command exits, times out, overflows its output or is cancelled, and the
  call returns once no process is left. If the kernel dies, the job dies with
  it; start-up reconciliation deletes AppContainer profiles whose kernel is
  gone.
- **Launch:** `CreateProcessW` with the program resolved to a path in the
  workspace or the system program directories (batch files are refused: they
  would run through an implicit `cmd.exe`), arguments quoted for the standard
  command-line parser, exactly the three standard handles inherited (standard
  input is `NUL`), the workspace as working directory, and an environment of
  `PATH`, `PATHEXT`, `SystemRoot`, `windir`, `SystemDrive`, `TEMP`/`TMP` in
  the AppContainer's own folder, and `LOCALAPPDATA`/`USERPROFILE` (Windows
  needs them to start an AppContainer process and redirects them into the
  container's folder).

macOS and Windows refuse per-call escalations and network allow lists, and do
not run hooks or MCP stdio servers; those remain Linux-only. Windows also
refuses verification commands, which need a private workspace copy, and a
command cannot open the `NUL` device itself (AppContainers are refused it):
a program that starts children with null standard streams must give them
its own instead.

## Running the process sandbox in a container

The default container image has no command sandbox backend: agents get the
workspace file tools, and `run_command` and the git tools are refused. The
`runtime-sandbox` build target adds bubblewrap, git and the egress forwarder,
and turns process isolation on (`STARLINGS_SANDBOX_ISOLATION=process`):

```bash
docker build --target runtime-sandbox -t starlings:sandbox .
```

Release tags publish it as `ghcr.io/<owner>/<repo>:<version>-sandbox`.

bwrap creates user, mount, PID and network namespaces as an unprivileged
user. A container runtime's defaults forbid that, so the image needs extra
options, and each weakens the outer container:

| Layer | What blocks bwrap | Option |
|---|---|---|
| seccomp | Docker's default profile refuses `unshare`, `clone` with namespace flags, and `mount` | `--security-opt seccomp=<profile>` that allows them, or `seccomp=unconfined` |
| AppArmor | The `docker-default` profile denies `mount` | `--security-opt apparmor=unconfined`, or a profile that allows the mounts bwrap makes |
| Masked `/proc` | bwrap mounts a new `/proc`, which fails over masked paths | `--security-opt systempaths=unconfined` |
| Host kernel | Unprivileged user namespaces switched off (`kernel.unprivileged_userns_clone=0`, `user.max_user_namespaces=0`, or Ubuntu's `kernel.apparmor_restrict_unprivileged_userns=1`) | A host setting; nothing in the container can change it |

```bash
docker run -d \
  --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined \
  --security-opt systempaths=unconfined \
  -v starlings-data:/data -p 127.0.0.1:7777:7777 \
  starlings:sandbox starlings-server 0.0.0.0:7777
```

Do not use `--privileged` or add `CAP_SYS_ADMIN`; bwrap does not need either.

On Kubernetes the equivalents are `securityContext.seccompProfile`
(`Unconfined` or a `Localhost` profile), an AppArmor profile of `Unconfined`
or your own, and `procMount: Unmasked`, which requires `hostUsers: false`
(a pod in its own user namespace). Managed platforms that do not offer user
namespaces in a container, such as AWS Fargate, cannot run this variant;
use the default image there.

Because these options open the kernel's namespace and mount interfaces to the
container, run the sandbox variant inside a stronger boundary where you can:
a gVisor runtime (`runsc`), Kata Containers or a Firecracker microVM per
tenant. bwrap then runs inside that boundary. This combination has not been
tested by the project; check `run_command` works (for example `git
--version` through an agent) before relying on it.

## Limits compared with the Docker backend

| Control | Docker backend | Linux process sandbox | macOS process sandbox | Windows process sandbox |
|---|---|---|---|---|
| No shell, literal argv | yes | yes | yes | yes (quoted for the standard parser; batch files refused) |
| Wall-clock timeout (30 s) | container removed | launcher process group killed; the PID namespace dies with it, including children that left the session | supervisor stops every member of the sandbox instance, including children that left the session | job terminated |
| Output cap (1 MiB per stream, strict UTF-8) | yes | yes; overflow kills the sandbox immediately | yes; overflow stops the sandbox | yes; overflow terminates the job |
| Memory | cgroup limit (resident memory, whole container) | `RLIMIT_AS` = 4 × the sandbox memory budget, **per process, address space**. Not an aggregate resident-memory limit. | aggregate physical footprint of all members = the budget, **checked every 25 ms**; crossing it stops the command | job and per-process committed memory = the budget; allocations beyond it fail |
| Process count | `--pids-limit 64` | **Not enforced.** `RLIMIT_NPROC` is per user, not per sandbox, and is ignored for root. A fork bomb is bounded only by the timeout. | 64 members, **checked every 25 ms**; crossing it stops the command. Per-user `RLIMIT_NPROC` backstop. | 64 active processes in the job; further creation fails |
| CPU | 1 CPU | **Not enforced.** | **Not enforced.** | one processor's worth (hard rate cap) |
| Open files | 1024 | 1024 (`RLIMIT_NOFILE`) | 1024 (`RLIMIT_NOFILE`) | no per-process handle limit |
| Core dumps | n/a | disabled (`RLIMIT_CORE` = 0) | disabled (`RLIMIT_CORE` = 0) | n/a |
| Disk | image is read-only, tmpfs 64 MiB | `RLIMIT_FSIZE` = the sandbox disk budget, **per file**. `/tmp` is a tmpfs without a size cap of its own. No aggregate quota. | `RLIMIT_FSIZE` = the disk budget, per file | **No limit** |
| Root filesystem | pinned image | the host's `/usr` (read-only) | the host's system volume (read-only) | the host's system directories (read-only to AppContainers) |
| Network | none | none, or the policy proxy below | none | none |

Aggregate memory, CPU, and process-count limits need a delegated cgroup, which
an unprivileged process does not have by default. Use the Docker backend when
those limits matter.

## Network

A command has its own network namespace containing only a loopback interface,
so by default it can reach nothing — not the host's loopback either.

When the sandbox's allow list (plus any granted escalation) is non-empty, the
kernel starts a forward proxy (`netfilter.rs`) for the duration of that one
command, listening on a Unix socket in a private `0700` directory. The socket
directory is bound read-only into the sandbox, and the command is started under
`starlings-sandbox-forwarder`, a small helper that listens on
`127.0.0.1:3128` inside the sandbox and relays bytes to that socket.
`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` (and lower-case forms) point at it.
Programs that ignore proxy variables have no network.

The proxy accepts `CONNECT host:port` and absolute-form HTTP/1.x requests and
enforces, in order:

1. the deny list (exact names or `*.domain`); **deny wins**, including over
   an approved escalation;
2. the port (80 and 443 unless `allowed_ports` says otherwise);
3. no IP-literal target unless that exact address is on the allow list
   (decimal/hex/short IPv4 spellings count as literals);
4. the allow list (exact names or `*.domain`);
5. after resolution, every address must be public: one loopback, link-local,
   private, CGNAT, or other special-use address in the answer refuses the
   request. The proxy connects only to the addresses it checked, so a changed
   DNS answer cannot redirect the connection. An explicitly allow-listed IP
   literal is exempt, because the operator named that exact address.

Every decision, allowed or denied, is sent to the kernel audit sink (the same
sink the syscall gate writes to) as a `net` event for `run_command`, with the
target as an opaque digest.

The helper is built with the kernel (`cargo build -p starlings-kernel --bin
starlings-sandbox-forwarder`) and is looked up at `sandbox.forwarder_path`,
then `STARLINGS_SANDBOX_FORWARDER`, then next to the running executable. If it
cannot be found the command still runs, **without** network, and its result
reports `"network": "none"`. The proxy does not inspect TLS and is not wired
to the Docker backend, which stays network-less.

## Per-call escalation

A `run_command` call may carry a typed request for more than the defaults:

```json
{
  "command": "cargo",
  "args": ["fetch"],
  "escalation": {
    "justification": "download the locked dependencies",
    "wants": [{"network_host": "static.crates.io"}, {"writable_path": "/srv/cargo-cache"}]
  }
}
```

It is evaluated in this order:

1. **Hard denials** that no approval can override: an empty justification; a
   writable path that is relative, not canonical, a symbolic link, missing,
   `/`, a system directory, a protected name, or that contains or lies inside
   the Starlings data directory; a network host that is an IP literal, a
   pattern, or on the deny list.
2. **Policy:** wants covered by `[sandbox.escalation]` are granted.
3. **Approval:** anything else needs one exact, single-use grant from a
   trusted in-process operator: `AgentKernelImpl::approve_command_escalation`.
   The grant is stored in the syscall gate's existing approval table, bound to
   the agent, the command, its arguments, and the request, and consumed when
   the command runs. Without it the call fails with
   `sandbox escalation requires User approval (EACCES)`.
   `command_escalation_verdict` reports which case applies without running
   anything.

The escalation grant is additional to the tool's own approval. The gate
consumes the tool approval before the sandbox evaluates the escalation, so a
client should check `command_escalation_verdict` and grant both before the
call. A granted writable path is bound read-write at its own path for that one
command; a granted host is added to the proxy allow list for that one command.
The Docker backend refuses calls that carry an escalation. No client (CLI,
TUI, desktop) offers an escalation approval prompt yet.
