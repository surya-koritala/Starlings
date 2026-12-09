# Flock

A flock runs many tasks of one kind. A **lead** meets a new kind of task,
researches it once and writes a **skill**: the procedure, its pitfalls, the
tools it needs and the checks that say when a run is done. **Followers** then
run that skill on every task of the kind, in parallel and on a cheaper model
if you like. Every follower run is checked by an independent verifier, and
the results score the skill: a skill that keeps failing is refined from the
failing runs, and retired if refining does not help.

The flock is user space (`harness::flock`). It reaches the kernel only
through `harness::KernelPort`, and every rule that matters is kept by the
kernel: the gate decides every tool call, the knowledge base is the memory
store, skills are the skill store, and a skill is enabled only by the kernel
on signed evidence.

Nothing on this page has been run against a live model. The tests use a
scripted in-process provider (`crates/harness/tests/suite/flock.rs`).

## Words

| Word | Meaning |
|---|---|
| Task family | A kind of task that recurs. Its key, `flock:<family>`, is the memory project its agents work in and the scope its knowledge and skill are kept in. |
| Lead | The agent that researches a family and writes or refines its skill. |
| Follower | An agent that runs one task of the family with the skill loaded. |
| Knowledge base | The family's memory entries of kind `finding`, `document` and `run_result`, each with its source and date. |
| Evidence | The record of one follower run. |

## The loop

```
task ──▶ route ──┬── family has a usable skill ──▶ followers ──▶ evidence ──▶ score
                 │                                                          │
                 └── new family, or skill retired ──▶ lead ◀────────────────┘
                                                        refine (or retire)
```

1. **Route.** A `--family-hint` names the family. Otherwise the task is
   matched against every family's skill (its name and description, by
   keyword) and knowledge (the memory store's vector and keyword ranking over
   findings, documents and run results). The best match at or above
   `route_threshold` (0-1000, default 450) wins; otherwise the task opens a
   new family.
2. **Lead.** A read-only sub-agent in the gate's research mode: every tool
   that changes state is refused. It reads the workspace, the family's
   knowledge and, when refining, the runs that failed or deviated. Each
   finding it reports must name a source it really used: a path it read (the
   entry records the read's result digest), a URL it fetched, or one of the
   runs it was given. A finding without one is dropped and counted. It then
   writes the skill, which cites the entries it rests on.
3. **Followers.** Each is a sub-agent with a private copy of the root
   agent's workspace, on the follower provider, running the plain agent loop
   with the skill loaded into every turn (below). A lead and a follower
   have no step, token or time budget of their own by default; they work
   until the model says the task is done (`[orchestrator.child]` in
   `docs/HARNESS.md` sets opt-in ceilings). Up to `max_parallel` run at
   once. The lead's own model runs the first task after it writes a skill. A
   follower that cannot follow a step reports a deviation; questions it asks
   are answered with a refusal, and calls that need an approval are refused
   (commands that run contained in its private copy need none when
   `[sandbox.contained_commands] approve` is on; see `docs/SANDBOX.md`).
4. **Verify.** The independent verifier (`docs/HARNESS.md`) runs the skill's
   done-checks in the follower's workspace. The result is a signed
   verification record naming the skill's digest and done-checks.
5. **Evidence.** One record per run: family, skill and version, task, the
   follower's provider and model (from its receipt), each check's result,
   tokens, tool calls, tools used, denied calls, deviations, changed files
   and the changes themselves (an `apply_patch` envelope), the follower's
   answer, receipt ids and the verification record id. The record is kept in the
   root agent's storage, and a one-line run result, sourced to the record, in
   the family's knowledge.
6. **Score.** Per skill version, over its last `window` runs (default 10),
   once it has `min_runs` (default 3): pass rate, mean tokens, deviation rate
   and denials.
   - **Keep** a version whose scored runs all passed, however many of them
     reported deviations: a model that reports every adaptation as a
     deviation leaves nothing to refine.
   - **Refine** when the pass rate is below `refine_below_percent` (60), or
     when runs that deviated passed more often than runs that followed the
     skill (compared only when both kinds ran). The lead re-researches with
     those runs and writes version n+1, which starts on probation again.
   - **Retire** when a refinement would be needed after `max_refinements` (2).
     The family goes back to the lead, which writes the next version from
     scratch.
   - With `refine` off (`--no-refine`) every version the lead wrote first is
     kept, whatever its score.

## Skills a flock writes

A flock's skill is an ordinary skill (`docs/SKILLS.md`) stored in the
family's project scope as `agent_authored`, `unsigned` and `untrusted`, with a
declaration that must list its done-checks. It bundles no files or scripts.
The record also carries:

- **Probation** (`SkillRecord::probation`): the state (`probation`,
  `promoted` or `retired`), the flock, the passes required, and the trials,
  passes and policy denials counted. Only the kernel changes it.
- **Provenance** (`SkillRecord::provenance`): the family, the knowledge-base
  entries the version cites, the runs it was refined from, and the version
  and digest it replaced. Each version is also in the skill audit log.

A new or refined version starts **on probation**: disabled, listed nowhere,
and loaded only into trial runs of the flock that wrote it. The kernel counts
a trial (`AgentKernelImpl::record_flock_trial`) only from a verification
record whose signature verifies against the installation key, that is of the
follower's own run, that names this version's digest and exactly its
done-checks, and that is the first counted for that follower; the follower
must work in the flock. The policy denials are read from the follower's own
signed receipts. After `required_passes` verified passes (default 5) with no
denial in any trial, the kernel **enables the skill in the flock's own
scope**: agents working in the family's project can see and load it. It
stays unsigned and untrusted, so it cannot be exported, and sharing it any
further needs a person: signing and installing it, or enabling it in a wider
scope, as for any skill.

The lead keeps a skill short, because every follower carries it into
every turn: at most 15 steps and 10 pitfalls, each at most 600 characters,
and at most 8,000 characters in all with the done-checks and sources. A
longer skill is sent back to the lead with the reason, as a refused
done-check is. Steps are numbered by the flock; a number the lead wrote
before a step is removed. While a skill is pinned, the memory entries it
cites (its provenance lists them) are not added to the follower's turns
again: the kernel leaves them out of the "Relevant memories" block, and
entries the skill does not cite are still given.

The lead is told whether the workspace is a git repository. Where it is
not, the kernel offers no git tool to any agent working there (a command
sees only its workspace, so git cannot work), and the lead's list of
state-changing tools leaves them out.

A skill is loaded into a follower's turns by pinning
(`AgentKernelImpl::pin_flock_skill`, refused unless the agent works in the
flock and the skill is on probation or promoted). At the start of every turn
the executor gives the model the skill's text as unverified data and, as for
any untrusted skill, restricts the turn: state-changing tools the skill does
not declare are refused (`OutsideSkillDeclaration`). A pin that can no longer
be loaded leaves the turn read-only. Declaring a tool grants nothing: it
still needs its capability, MAC and approval. The keys behind memory
projects and pins cannot be written by the `kv_put` tool.

## Done-checks

Declared under `starlings:` in the front matter, by id:

```yaml
starlings:
  tools: [write_file]
  done_checks:
    note-exists:
      kind: file_exists
      path: notes/today.md
    tests:
      kind: tests_pass
      command: cargo
      args: [test, -q]
```

or in `skill.toml` as `[done_checks.<id>]` tables. Kinds: `file_exists`,
`file_absent`, `file_contains` (`path`, `pattern`, optional `regex`),
`command_succeeds` and `tests_pass` (`command`, `args`), and `answer_cites`
(no fields). Paths are relative to the workspace and may not contain `..`.

`answer_cites` is for tasks that ask a question. The follower's report gives
its answer and the workspace paths it rests on (`sources`, each a path or
`{path, quote}`); the check passes when the answer is not empty, it cites at
least one path, every cited path exists, and every quoted value is in the
file it is quoted from. Whitespace is compared as single spaces, and a quote
that joins several passages (`A; B`, `A / B`, list items joined as
`A. - B.`) passes when each passage is in the file.

A done-check must hold for every task of the family. When the lead writes a
skill, a file check (`file_exists`, `file_absent`, `file_contains`) with an
absolute path is refused, and so is one without a `why` saying why every task
of the family has that path; the reason goes back to the lead, which writes
the skill again. The lead is asked to prefer the project's own test or build
command, to name and describe the family rather than the task it researched,
and, when it refines, to fit the skill to every task of the family rather
than to the last failing run.

Command checks run only when `run_check_commands` (`--run-check-commands`)
and the verifier's `allow_commands` (`[orchestrator.verifier]`) are both on,
in a sandbox that may run programs (`[sandbox] isolation = "process"`, a
container, or `[sandbox.contained_commands] approve`, which runs followers'
and verifiers' commands in the process sandbox; the default filesystem
isolation refuses every command): each follower's run is then recorded as a plan
(the skill digest and the task) approved by configuration, so the kernel can
grant the verifier exactly those commands. Otherwise they are reported as not
verified, and such a run is not a verified pass.

Before a skill is accepted its done-checks are tried on the task's
workspace as it is, before any work: the file checks always, the command
checks with both settings on (below). What each check did there is kept.
While the version is on probation and its checks have been tried on fewer
than two different task workspaces (told apart by their file lists), they
are tried again on each new workspace before any follower runs there, and
must behave as on the first: a check that held on one task's files and
fails on another's (a file of one project, such as
`bmk/commands/__init__.py`) names something of one task, not of the
family. Such a version is not accepted: the lead writes the next version
with the reasons, before the followers run (a `refined` event; it counts as
a refinement).

The checks are tried exactly as after a follower: a follower that takes no
turn is started on a private copy of the workspace, its run is approved by
configuration for those checks alone, and its verifier runs them (commands
contained, on a copy, without network). The lead stays read-only
throughout. A command check whose program is not installed where it runs
is refused, and so is a check that fails there (it
names something only one task adds), unless the lead marks it
`"fails_before": true` because every task of the family starts with it
failing (a family that fixes failing tests). The reasons go back to the lead,
which is asked to take the command from the files that define how the
project runs its tests (`pyproject.toml`, `setup.cfg`, `tox.ini`,
`Makefile`, `package.json`, `CONTRIBUTING` and similar).

## Running it

```bash
starlings flock run --family-hint release-notes \
  --lead-provider anthropic --lead-model <model> \
  --follower-provider openai-compatible --follower-base-url http://gpu-host:8000/v1 \
  --follower-model <model> --followers 4 --passes 5 \
  "Write the release note for 1.2" "Write the release note for 1.3"
```

The flock's state belongs to one durable root agent, `flock-root`, working
in the directory of the first run; later runs from that directory reuse it.
Followers copy the root's workspace, so a run from another directory is
refused (use another data directory for another project). `--json` prints the report:
routes, one evidence record per run, the skill events (family opened, skill
written, promoted, refined, retired) and each family's status and score. The
exit status is 0 when every run passed its done-checks.

Each role's provider defaults to `[provider]`; `--lead-*` and `--follower-*`
register another provider (or another model of the same one) under the ids
`flock-lead` and `flock-follower`, with keys and endpoints read as in
`docs/PROVIDERS.md`. Followers' changes stay in their private workspaces,
which are removed when they finish; each run in the report lists the files it
changed, carries them as an `apply_patch` envelope the caller may apply, and
has the follower's answer.

From code (for example a benchmark rig):

```rust
let flock = harness::flock::Flock::new(port, root_agent, harness::flock::FlockConfig {
    lead_provider: Some("anthropic".into()),
    follower_provider: Some("local".into()),
    ..Default::default()
});
let report = flock.run(tasks).await?;
```

`Flock::evidence(family)` returns every run record of a family and
`Flock::status(family)` its skill and score.
