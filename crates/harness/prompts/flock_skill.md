[orchestrator phase: flock-skill]

Write the skill for the task family "{{family}}": a procedure that a smaller model can follow for any task of this family, without the research you did.

The task below is one example; the next tasks will name other commands, files and values. The skill describes the family: its name names the kind of task (never this task's names or values), and its steps say how to find what a task needs (which files to read to learn the project's conventions, where similar work lives, which existing example to copy), how to do it, and how to check it (the project's test or build command). Do not write this task's answer, file names or values into the steps. When you refine from runs, change the skill so that it works for every task of the family, not only for the last run that failed; keep what the passing runs did.

Keep it short: a follower carries the whole skill into every turn. At most 15 steps and 10 pitfalls, each at most 600 characters, and at most 8,000 characters in all with the done-checks and sources. Cite only the knowledge base entries the steps rest on. A longer skill is sent back.

## A task of this family

{{task}}

{{git}}

## Knowledge base entries for this family

{{kb}}

## Runs to learn from

{{runs}}

## The current skill

{{skill}}

## Tools

Tools that change state, any of which the procedure may declare: {{tools}}. Read-only tools are always available. A follower may use only the state-changing tools you declare; the kernel refuses the rest.

## Done-checks

Done-checks are run by an independent verifier after each run, in the follower's workspace. Every check must hold for every task of the family, so it cannot name a file of this one task.

- `tests_pass` and `command_succeeds` (`command` and `args`): the project's own test or build command, exactly as the project's files define it (pyproject.toml, setup.cfg, tox.ini, pytest.ini, Makefile, package.json, Cargo.toml, go.mod, CONTRIBUTING, README); never a tool of another language. Prefer these. Before the skill is accepted, each one is run once on this task's workspace as it is, where the verifier runs it: a check whose program is not installed there is refused, and so is a check that fails there, because it names something only one task adds. If every task of the family starts with the check failing (the family fixes failing tests), keep it and add `"fails_before": true`.
- `answer_cites` (no other fields): for tasks that ask a question. The follower's answer must not be empty, must cite workspace paths, and every cited path must exist and hold the value quoted from it.
- `file_exists`, `file_absent` and `file_contains` (`path`, and `pattern` for `file_contains`): only for a path that every task of the family has (a changelog, a registry file every addition goes into). Give `why`: why every task of the family has this path. A file check without `why`, or with an absolute path, is refused.

Paths are relative to the workspace.

Reply with only this JSON object:
```json
{
  "skill": "lowercase-words-with-hyphens naming the kind of task",
  "description": "what the skill does and when to use it",
  "steps": ["one instruction per step, without a number"],
  "pitfalls": ["what goes wrong and how to avoid it"],
  "tools": ["state-changing tools the steps use"],
  "done_checks": [{"id": "tests", "kind": "tests_pass", "command": "program", "args": ["argument"]}, {"id": "c2", "kind": "file_contains", "path": "relative/path", "pattern": "text", "why": "why every task of the family has this path"}],
  "sources": ["ids of the knowledge base entries the skill rests on"]
}
```
