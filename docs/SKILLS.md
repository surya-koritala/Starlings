# Skills

> In open security mode (the default of the CLI, desktop app, gateway and
> jobs) loading a skill restricts no tools and imported skills are enabled at
> once; the restrictions below apply in guarded mode. See
> [SECURITY_MODES.md](SECURITY_MODES.md).

A skill is a reusable procedure: a `SKILL.md` file with instructions, and
optionally reference files and scripts beside it. An agent sees the names and
descriptions of the skills available to it and loads one when a task matches.

Three rules hold for every skill:

1. A skill can never do more than it declares.
2. A skill that is shared must be signed.
3. Loading a skill never widens what an agent can do.

The Linux analogue is a loadable kernel module with module signing: a module
is checked against a trusted key before it loads, and an unsigned one taints
the kernel and is marked as such. The turn restriction below is the analogue
of `PR_SET_NO_NEW_PRIVS` with a seccomp filter: it can only narrow.

The tests use a scripted in-process provider. The starter library, the
skill index and a review-written skill (loaded by a later session) were also
run against Claude Haiku 5.5.

## Format

A skill is a directory:

```
changelog-entry/
  SKILL.md           required
  skill.toml         optional Starlings declaration
  references/...     optional files, read on demand
  scripts/...        optional scripts
```

`SKILL.md` follows the published Agent Skills format: YAML front matter
between `---` lines, then a Markdown body.

```markdown
---
name: changelog-entry
description: Add an entry to CHANGELOG.md under [Unreleased].
license: Apache-2.0
allowed-tools: Read, Grep, Edit, Bash
metadata:
  author: someone
---

# Add a changelog entry
...
```

| Field | Required | Notes |
|---|---|---|
| `name` | yes | 1 to 64 bytes, lowercase letters, digits and single hyphens; must equal the directory name when installed from a directory |
| `description` | yes | up to 1024 bytes |
| `license` | no | free text |
| `allowed-tools` / `allowed_tools` | no | space or comma separated, or a YAML list |
| `metadata` | no | map of strings; `metadata.version` is used as the version if nothing else gives one |
| `compatibility` | no | free text |
| `starlings` | no | the declaration, see below |

Unknown top-level keys are kept out of the record and do not fail the load, so
a skill written for another runtime loads unchanged.

The workspace has no YAML dependency, so the front matter is read by a strict
parser for the subset skills use: block maps, block and flow lists, plain and
quoted scalars, `|` and `>` block scalars, and comments. Anchors, aliases,
tags, merge keys, multiple documents and tabs for indentation are rejected.
The parser is bounded (16 KiB of front matter, 512 lines, depth 4) and is
property-tested never to panic.

Limits: `SKILL.md` 256 KiB, 64 files, 256 KiB per file, 2 MiB in total,
directory depth 8. A directory containing a symbolic link, a path that leaves
the directory, a non-UTF-8 path or a special file is refused; nothing is
followed.

## The Starlings declaration

A skill says what it needs either under a `starlings:` key in the front matter
or in a `skill.toml` beside `SKILL.md` (not both):

```toml
version = "1.0.0"
tools = ["edit_file", "run_command"]
capabilities = ["CAP_FILE_WRITE"]
network_hosts = []
runs_scripts = true
```

| Key | Meaning |
|---|---|
| `tools` | Starlings tool names the procedure uses that change something |
| `capabilities` | capabilities those tools need; shown to the user, never granted |
| `network_hosts` | hosts the procedure talks to; shown to the user |
| `runs_scripts` | whether the bundled scripts are meant to be run |
| `done_checks` | checks, by id, that say when a run of the procedure is done: `file_exists`, `file_absent`, `file_contains`, `command_succeeds`, `tests_pass`, `answer_cites` (see [FLOCK.md](FLOCK.md#done-checks)) |

A skill with no declaration is **instructions-only**: it declares no tools and
no scripts. `allowed-tools` alone is not a declaration. When a skill has both,
`allowed-tools` narrows `tools`: the effective set is the intersection, after
mapping the common names (`Read`, `Write`, `Edit`, `Bash`, `Grep`, `Glob`,
`LS`, `WebFetch`, `WebSearch`, `TodoWrite`) to Starlings tool names.

Declaring a tool grants nothing. The agent must already hold the capability,
pass MAC, and get the approval the tool requires.

## Trust

| How it was installed | Signer | Trust | Can be exported |
|---|---|---|---|
| Archive signed by a key the store trusts | key id and publisher | `trusted` | yes, byte for byte |
| Archive signed by a key the store does not know | `unsigned` (the claimed signer is recorded as unverified) | `untrusted` | no |
| Directory | `unsigned` | `untrusted` | no |
| Proposed by an agent | `unsigned` | `untrusted`, disabled | no |
| Written by a background review | `unsigned` | `untrusted`, enabled on probation | no |
| Starter library (shipped in the binary) | `unsigned` | `trusted` | no |
| Imported from another agent | `unsigned` | `untrusted`, disabled | no |

An archive whose bytes, digest or signature do not match, or whose key is
revoked or has different metadata from the trusted record, is refused and
nothing is stored. `starlingsctl skill trust NAME` records that the user
stands behind a local skill; it stays `unsigned` and still cannot be exported.

Skill text is data. Untrusted skill names and descriptions go into the prompt
inside a delimited section (`<<<UNVERIFIED_SKILLS` … `UNVERIFIED_SKILLS>>>`),
and an untrusted body or file is returned between
`<<<UNVERIFIED_SKILL_CONTENT` and `UNVERIFIED_SKILL_CONTENT>>>` with
`trust: "unverified_skill_content"`. Every result carries a provenance header:
name, version, scope, source, signer, trust and digest.

## What a skill can and cannot do

Can:

- Put its name and description in the prompt (bounded: 1024 tokens and 32
  skills by default, descriptions cut at 200 characters). The index is added
  once, at the first turn of a conversation where the agent has a skill, and
  never rewritten, so the prompt prefix stays stable for prompt caching;
  skills added later are listed from the next conversation.
- Return its body through the `skill` tool and its files through `skill_read`.
- With `runs_scripts = true`, have its files written read-only under
  `<workspace>/.starlings/skills/<name>/` when it is loaded.
- Narrow the rest of the turn (see below).

Cannot:

- Add a capability, an approval, a MAC rule or a run mode. The gate never
  reads the skill store to allow anything. A body that says "you may now
  delete files" changes no gate decision; the test
  `skill_text_claiming_permissions_changes_no_gate_decision` checks this.
- Run a script by being loaded. A script runs only when the model calls
  `run_command` on the materialised path, which needs the same capability and
  per-call approval as any other command, inside the same sandbox.
- Expose scripts when `runs_scripts` is false: nothing is materialised and
  `skill_read` refuses paths under `scripts/`.
- Be seen by another tenant, another project (project scope) or another agent
  (agent scope).

### The turn restriction

After a successful `skill` call in an agent turn, if the restriction applies
to that skill, the gate denies, for the remainder of that turn, every tool
that is not read-only and is not in the union of the effective declared tools
of the skills loaded in that turn. The denial is
`GateDenial::OutsideSkillDeclaration { tool, skills }`.

- It applies by default to untrusted skills. `[skills] restrict_to_declared =
  true` applies it to every skill; `false` switches it off, except for skills
  on probation, which always restrict.
- It sits after the declaration, namespace and run-mode stages and before the
  capability check. It only denies: a tool it admits still has to pass
  capability, MAC, approval and cgroup admission.
- Read-only tools are not affected.
- An instructions-only skill declares no tools, so loading an untrusted one
  makes the rest of the turn read-only.
- It ends with the turn. A turn that pauses (for an approval or a question)
  keeps it, and it is rebuilt from the conversation when the turn resumes,
  including after a restart.
- It is applied by the agent executor. A `skill` call made directly over the
  wire protocol or MCP, outside an executor turn, returns the text and
  installs no restriction; such callers have no turn to restrict.

`network_hosts` and `capabilities` are recorded and shown; they are not
enforced separately. Network access stays governed by the agent's capability
and sandbox policy.

## Tools

| Tool | Arguments | Notes |
|---|---|---|
| `skill` | `name` | returns the body; read-only |
| `skill_read` | `name`, `path`, `offset` | returns up to 64 KiB of one file; read-only |
| `skill_propose` | `name`, `description`, `body` | stores a proposal; a write |

`skill` and `skill_read` are offered to a model only when its agent can see at
least one enabled skill. `skill_propose` is offered only with
`[skills] offer_propose = true`; it is registered and callable either way.

## Skills an agent writes

`skill_propose` stores an instructions-only skill in the agent's own scope:
source `agent_authored`, `unsigned`, `untrusted`, **disabled**. It is not
listed in any prompt and cannot be loaded until a person runs
`starlingsctl skill enable NAME --scope agent:AGENT_ID`. An agent can hold at
most 32 pending proposals.

A memory entry of kind `Procedure` (see `docs/MEMORY.md`) can be turned into a
proposal with `SkillStore::propose_from_memory`; the result is the same
disabled, untrusted proposal.

## Skills a review writes

After tool-heavy turns (`[skills] review_tool_calls` tool calls since the
last skill review, default 10; 0 turns it off) the background review of
[MEMORY.md](MEMORY.md#memory-that-fills-itself) may also write one skill, or
patch one it wrote. A skill written this way is:

- `AgentAuthored`, `unsigned`, `untrusted`, in the tenant's **global** scope
  and **enabled on probation**: every agent of the same user lists and can
  load it, and loading it always restricts the turn to read-only tools and
  the tools it declares;
- declared with only the state-changing tools the reviewed turns actually
  ran (the model's list can narrow that set, never widen it);
- never exportable: sharing it means packing and signing its directory.

The user ends the probation by standing behind it (`starlings skill trust
NAME`), or removes it.

### Writing rules

The kernel refuses a self-written skill that breaks these rules
(`skills::lint_self_written`), and the review's instruction states them:

- It describes the **class of task**, never a specific project: it may not
  contain the workspace path, its directory name, the home directory or any
  other absolute path on the machine. Project facts belong in project memory.
- It keeps **rules, not stories**: no narrative ("in this session", "we
  tried", "it turned out"), no dates, no ticket or pull-request numbers.
  Steps, then pitfalls, each pitfall a rule with its reason.
- It **points to the repository's convention files** (`AGENTS.md`,
  `CLAUDE.md`, `CONTRIBUTING.md`) instead of copying them: a line of 60 or
  more characters taken from the loaded project instructions is refused.
- One line of description (at most 160 characters) and a body of at most
  8 KiB.

A name already used in the tenant is never taken over: a review cannot
replace an installed, imported or starter skill.

### Patching from the failing run

A review whose turns loaded a skill it wrote, and in which a step failed or
the user corrected the procedure, patches that skill in place instead of
writing a new one: the reply names the exact text to replace (it must occur
once) and its replacement, based only on what the run showed (the review
makes one request and runs no tools). The result is the next patch version,
on probation again, with the previous version and digest recorded in its
provenance. Only an untrusted skill a review wrote can be patched this way.

### Curation

Each load of a skill is counted (`use_count`, `last_used_at`). At start-up
(`AgentKernelImpl::maintain_skills`) skills a review wrote are curated by
disuse, counting from the last use, or from when they were written if never
used:

| Unused for | State |
|---|---|
| `skills.stale_after_days` (14) | `stale`: still listed and loadable |
| `skills.archive_after_days` (30) | `archived`: disabled, kept; `skill enable` brings it back |

Using a stale skill makes it active again. Skills a user installed, trusted
or imported, the starter library, and a flock's skills are never touched; a
flock's skills keep their verified-pass rules below.

## The starter library

Starlings ships 44 skills of its own, installed at start-up into the global
scope of the local tenant (`[skills] starter = true`, the default): writing
tests, fixing a failing test, debugging, refactoring, code review,
changelog entries, release notes, documentation, commit hygiene, branch
workflow, shell safety, dependency updates, performance investigation,
research with citations, exploring a codebase, implementing a feature, CI
failures, security review, pull-request descriptions, small scripts,
analysing a table of data, comparing options, drafting an email, checking
facts, meeting notes, organising files, planning a task, setting up a
recurring task, summarising a document, writing a skill, macOS Shortcuts
and Notes, a short story, titles and taglines, a poem to a brief, triaging
an email export, a follow-up sequence, a knowledge note, planning the week
and the day, prioritising a task list, comparing sources, a social post
thread and breaking a goal into delegated subtasks.
They are trusted (the binary vouches for them, like in-tree kernel modules),
declare the tools they use, follow the writing rules above, and point to
each repository's own convention files. A newer release upgrades them; a
starter skill the user disabled stays disabled (remove brings it back at the
next start, so disable instead). The text is in
`crates/kernel/starter-skills/`.

## The optional library

A further 141 skills ship in the binary but are not installed until asked
for, in 22 categories: software development, DevOps, data science, MLOps,
web development, security, research, media, creative work, productivity,
note-taking, communication, email, social media, finance, payments,
blockchain, health, gaming, smart home, MCP and autonomous agents. They are the
`builtin` source of the hub below: `starlings skill browse devops` lists a
category, `starlings skill install NAME` installs one (trusted, like the
starter library), and `starlings skill bundle install devops` installs a
whole category. `starlings skill reset NAME` puts a shipped skill back to
its shipped text. The text is in `crates/kernel/optional-skills/`.

## The skills hub

The hub finds skills in **sources**, in order: `builtin` (the libraries
above), index documents (the default is the repository's `index.json`,
which lists every shipped skill), git repositories, directories, and the
public registries `clawhub` and `skills.sh`, which are searched live (the
index format is in [PLUGINS.md](PLUGINS.md#indexes)). A ClawHub skill is
installed from its `SKILL.md` text; a skills.sh result is found by name in
its GitHub repository. Both are audited and installed unsigned and
untrusted like any outside skill.

```bash
starlings skill search QUERY [--source SOURCE]
starlings skill browse [CATEGORY] [--source SOURCE]
starlings skill install NAME|DIR|GIT_URL[#SUBDIR] [--source SOURCE] [--scope SCOPE] [--force]
starlings skill audit NAME|DIR|--all
starlings skill update [NAME] [--check]     # also: skill check
starlings skill diff NAME                   # installed text against its source
starlings skill reset NAME                  # a shipped skill back to its shipped text
starlings skill publish SKILL_DIR --to INDEX_DIR
starlings skill tap list|add SOURCE|remove SOURCE
starlings skill bundle list|show NAME|install NAME
starlings skill curate [--dry-run]
starlings skill curator [status] | pause | resume | pin NAME | unpin NAME | archive NAME
starlings skill list-modified               # installed skills that differ from their source
starlings skill snapshot [--to FILE]        # every installed skill, text and files
starlings skill import FILE                 # a snapshot, shipped ones from this release
starlings skill config [KEY [VALUE...]]     # show or set [skills] keys; no VALUE unsets
starlings skill opt-out NAME|--all          # keep a shipped skill (or the starter set) off
starlings skill opt-in NAME|--all
starlings skill repair-official             # shipped skills missing or changed: shipped text again
starlings skill inspect NAME                # record, tools, files, origin, audit and body
starlings skill pending                     # drafts agents wrote, waiting for you
starlings skill approve NAME | reject NAME
```

Every skill that does not ship with Starlings is **audited before it is
stored**: the same scan as plugins (prompt injection, exfiltration,
credential access, destructive commands), with each finding's file, line and
rule. `[skills] audit = "warn"` (default) installs and shows the findings,
`"block"` refuses a dangerous skill unless `--force` is given. Installed this
way a skill is unsigned, untrusted and restricted exactly as `skill install
DIR` makes it. `audit --all` rescans what is installed. Where each skill came
from is kept, so `update` fetches it again (`--check` only reports) and
`diff` shows what changed. `publish` copies a skill into an index directory
and rewrites its `index.json`; push that directory and others add it with
`skill tap add URL`. `curate` runs the disuse pass now and switches off the
less used of two self-written skills that say nearly the same thing.

In the chat: `/skills search|browse|install|audit|update|diff|bundle ...`
do the same on the running session's store, `/NAME [TEXT]` runs an enabled
skill as a turn (`[skills] slash_commands = false` turns that off), and
`/learn [WHAT]` asks the agent to write a skill from this conversation, a
directory or a URL with `skill_propose`; the draft stays off until
`/skill enable NAME`. `/skills inspect NAME`, `/skills pending` and
`/skills approve|reject NAME` review drafts in the chat.

`/curator` shows the curator; `/curator pause|resume|pin NAME|unpin
NAME|archive NAME` are the same as `skill curator`, and `/curator
consolidate` finds skills the agent wrote that overlap (more than about
half their words shared) and starts a turn in which the model merges each
pair with `skill_manage`: edit the more used one to keep every rule, delete
the other. A pinned skill is never staled or archived by disuse; a paused
curator (`[skills] curator = false`) does not run at start-up.

## Skills an agent manages

`skill_manage { action, name, description?, body?, old?, new? }` lets an
agent `create` a draft (as `skill_propose`: disabled until the user enables
it), and `edit`, `patch` (replace text that occurs once) or `delete` a skill
**it** wrote. A skill someone installed, trusted, shipped, or that another
agent wrote is refused. An edit keeps the skill untrusted, its declared
tools and whether it is enabled, so it never widens a right. It is offered
next to the skill tools (`[skills] offer_manage = true`, the default).

## Template variables and inline commands

When a skill is read, `{{date}}`, `{{os}}`, `{{arch}}`, `{{workspace}}`,
`{{skill_name}}` and `{{skill_dir}}` are replaced (`[skills] template_vars`,
on by default). In a **trusted** skill, `` !`command args` `` is run when the
skill is read (`[skills] inline_shell`, on by default), at most eight per
skill: each is an ordinary `run_command` call of the agent, through the
gate, its hooks and its approvals, with no shell; its output (or the gate's
refusal) replaces the command in the text. An untrusted skill's commands
stay text.

## Preloading with `--skills`

`starlings -s NAME,NAME` (or `[run] skills`) puts the text of those skills
in the system prompt from the first turn, delimited and marked trusted or
unverified, with no tool call needed; a name that is not installed and
enabled is reported in the prompt instead.

Skills kept in directories are picked up when a session starts:
`[skills] external_dirs` are installed into the global scope, and with
`project_discovery` a workspace's `.agents/skills` and `.claude/skills`
(`project_dirs`) into that project's scope, unsigned and untrusted, and
re-read when they change. Skills a plugin ships in its `skills/` directory
are installed the same way while the plugin is enabled.

## Skills a flock writes

A flock (`docs/FLOCK.md`) stores each version of a family's skill with
`SkillStore::write_flock_version`: in the family's project scope,
`agent_authored`, `unsigned`, `untrusted`, disabled and **on probation**,
with its done-checks and the knowledge-base entries and runs it came from.
It is loaded only into trial runs of that flock, by pinning, until the kernel
has counted the required verified passes with no policy denial; the kernel
then enables it in that scope and nowhere else. Exporting it or enabling it
anywhere wider stays a person's decision.

## Commands

All of these work on the local data directory. They open the store directly,
so they cannot run while a server holds that directory.

```bash
starlings skill install https://github.com/OWNER/REPO[#SUBDIR]   # or a path
starlings skill list|show|enable|disable|trust|untrust|remove NAME
starlingsctl skill keygen PUBLISHER KEY_ID PRIVATE_KEY_FILE PUBLIC_KEY_FILE
starlingsctl skill pack SKILL_DIR --key PRIVATE_KEY_FILE --publisher PUBLISHER --key-id KEY_ID [--out FILE]
starlingsctl skill verify ARCHIVE --public-key PUBLIC_KEY_FILE
starlingsctl skill verify ARCHIVE                 # against the store's trusted keys
starlingsctl skill trust-key PUBLISHER KEY_ID PUBLIC_KEY_FILE
starlingsctl skill install ARCHIVE|DIR|GIT_URL[#SUBDIR] [--scope SCOPE]
starlingsctl skill list
starlingsctl skill show NAME [--scope SCOPE]
starlingsctl skill enable|disable|trust|untrust|remove NAME [--scope SCOPE]
starlingsctl skill export NAME OUTPUT_FILE [--scope SCOPE]
```

`starlings skill` takes the same commands as `starlingsctl skill`.
`install` accepts a skill directory, a signed archive, or a git URL
(`https://`, `http://`, `ssh://`, `git@`, `file://`; `#SUBDIR` picks a
directory of the repository). The repository is cloned shallowly into a
temporary directory with no prompts and only plain transports. A directory
or repository holding several skills (`*/SKILL.md` or `skills/*/SKILL.md`)
installs each of them, and one that fails to load does not stop the others.
Skills in the Agent Skills format install unchanged; without a Starlings
declaration they are instructions-only.

`starlings import claude-code|codex|openclaw|cursor` brings another agent's
skills over, disabled; see [IMPORT.md](IMPORT.md).

`SCOPE` is `global` (the default), `project:KEY` or `agent:AGENT_ID`. Store
commands accept `--data-dir DIR` and `--skill-tenant TENANT_ID`. `pack` always
signs; there is no unsigned archive. A worked example is in
`examples/skills/changelog-entry/`.

## The skill index in the prompt

Each request lists the enabled skills. With `[skills] index = "compact"`
(the default) a skill is listed by name and the first seven words of its
description; the `skill` tool returns the full description with the
procedure. Measured with Anthropic's token counter on 2026-12-09 (Claude
Haiku 5.5, default system prompt and core tools = 3,637 tokens):

| Starter skills and listing | Index tokens | First request |
|---|---:|---:|
| 30, full descriptions | 1,218 | 4,855 |
| 44, full descriptions | 1,757 | 5,394 |
| 44, compact (default) | 1,088 | 4,725 |

The index never changes between the turns of a conversation and sits before
the conversation's last user turn, which carries a prompt-cache breakpoint:
on providers with prompt caching it is written to the cache with the first
request and read from it (at the cache price) on every later one.

## Configuration

```toml
[skills]
enabled = true                # list skills and offer the skill tools
# restrict_to_declared = true # unset: untrusted skills only
prompt_token_budget = 2048
prompt_max_skills = 64
index = "compact"             # name + first seven words; "full": whole description
offer_manage = true           # offer skill_manage
template_vars = true          # {{date}}, {{os}}, {{workspace}}, ...
inline_shell = true           # !`command` in trusted skills, through the gate
curator = true                # disuse curation at start-up
offer_propose = false
review_tool_calls = 10        # 0 turns self-written skills off
stale_after_days = 14
archive_after_days = 30
starter = true
# The hub
sources = ["builtin", "https://raw.githubusercontent.com/surya-koritala/Starlings/main/index.json"]
audit = "warn"                # warn, block or off
external_dirs = []            # directories of skills installed at start-up
project_discovery = true      # a workspace's own skill directories
project_dirs = [".agents/skills", ".claude/skills"]
slash_commands = true         # /NAME runs an enabled skill
opt_out = []                  # shipped skills kept off (skill opt-out)
```

## Storage

A signed skill is an ordinary `.agent` archive (`docs/AGENT_PACKAGE.md`) whose
files have kind `skill`; signing, key trust, revocation and the audit trail
are the package registry's. Skill records and content are rows of the package
registry's history table under reserved names (`skill/...` and
`skill-content/<digest>`) that no package name can take, so they are covered
by backup and tenant erasure without a schema change. Each record holds name,
version, description, signer, declared needs, digest, enabled, scope, source
and trust.

## How this differs from running skills unsandboxed

Skill collections for other runtimes are usually installed by copying a
directory, and their scripts then run with the user's full rights whenever the
model decides to run them. Here an unsigned directory is accepted only as a
local, marked skill; the body is returned as untrusted data; scripts are
written read-only and run only through `run_command` in the sandbox with a
per-call approval; and an untrusted skill narrows the turn to what it
declared.

## Limits

- The store commands are local only. On a running server, the skills that
  apply to a thread can be listed and enabled or disabled with the
  conversation operations `thread_skills_list` and `thread_skill_set` (`/skills`
  and `/skill` in `starlings-tui` and `starlings acp`; see
  [PROTOCOL.md](PROTOCOL.md#operator-operations-on-a-thread)). Installing,
  signing, trusting and removing still need the local store.
- Agent-scoped skills belong to the tenant: erasing the tenant removes them,
  erasing one agent does not.
- A signed skill archive is also a well-formed agent package; installed as a
  package it is inert.
- There is no `skill rollback`; install the earlier archive again.
- The turn restriction is not part of the gate's authorization snapshot.
