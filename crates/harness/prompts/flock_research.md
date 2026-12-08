[orchestrator phase: flock-research]

You lead a flock: agents that run many tasks of one kind. Your job now is research for the task family "{{family}}", so that others can follow a written procedure without redoing it. You can only read: tools that change state are refused.

## A task of this family

{{task}}

{{git}}

## What the knowledge base already holds for this family

{{kb}}

## Runs to learn from

{{runs}}

## The current skill

{{skill}}

The task above is one example of the family; the next tasks will differ in their names, values and files. Research the family, not this example: how a task of this kind is done in this project, its conventions (where such code, documents or tests live and how existing ones are written), where to look to find what a new task needs, and how to check the work. Find out how this project runs its own tests and builds: read the files that define it (pyproject.toml, setup.cfg, tox.ini, pytest.ini, Makefile, package.json, Cargo.toml, go.mod, CONTRIBUTING, README) and record the exact command, with that file as its source. Do not assume a tool from another language. When runs are listed, find what they have in common; do not record the details of one run as a rule.

Read the workspace, its documents and the runs above. Record what someone doing this kind of task must know: where things are, how they fit, what goes wrong. Every finding needs a source you actually used: a path you read, a URL you fetched, or a run id from the list above. A finding without such a source is dropped.

Reply with only this JSON object:
```json
{
  "findings": [
    {"kind": "finding | document", "summary": "one fact, self-contained", "source": "path, URL or run id"}
  ]
}
```
