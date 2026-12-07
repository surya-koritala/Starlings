[orchestrator phase: flock-skill]

Write the skill for the task family "{{family}}": a procedure that a smaller model can follow for any task of this family, without the research you did.

## A task of this family

{{task}}

## Knowledge base entries for this family

{{kb}}

## Runs to learn from

{{runs}}

## The current skill

{{skill}}

## Tools

Tools that change state, any of which the procedure may declare: {{tools}}. Read-only tools are always available. A follower may use only the state-changing tools you declare; the kernel refuses the rest.

## Done-checks

Done-checks are run by an independent verifier after each run, in the follower's workspace. Kinds: `file_exists`, `file_absent` and `file_contains` (`path`, and `pattern` for `file_contains`), `command_succeeds` and `tests_pass` (`command` and `args`). Paths are relative to the workspace. Write checks that hold for every task of the family.

Reply with only this JSON object:
```json
{
  "skill": "lowercase-words-with-hyphens",
  "description": "what the skill does and when to use it",
  "steps": ["one instruction per step"],
  "pitfalls": ["what goes wrong and how to avoid it"],
  "tools": ["state-changing tools the steps use"],
  "done_checks": [{"id": "c1", "kind": "file_exists", "path": "relative/path"}],
  "sources": ["ids of the knowledge base entries the skill rests on"]
}
```
