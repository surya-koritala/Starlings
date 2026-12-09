---
name: ci-pipeline-authoring
description: Write or change a CI pipeline that is fast, reproducible, least-privilege and testable locally.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# CI pipeline authoring

Write a continuous-integration pipeline that runs the project's real checks the same way a contributor does, quickly and with no more access than it needs.

## Procedure

1. Find the existing pipeline definitions with `glob` and read them, together with the project's guides (AGENTS.md, CONTRIBUTING.md). Learn which CI system the project uses and follow its conventions; do not introduce a second system.
2. List the commands a contributor runs locally to install, build, lint and test, from the manifest's scripts, a task file or the README. Run each with `run_command` to confirm it works before putting it in a pipeline.
3. Make the pipeline call those same commands. When a step needs several lines of shell, move it into a script in the repository with `write_file`, so it can be run and debugged outside CI.
4. Decide the triggers: changes proposed for merge, pushes to the main branch, and tags for release work. Cancel superseded runs of the same branch.
5. Structure the jobs for fast feedback: cheap checks such as formatting and linting first, tests split into parallel jobs when they are slow, and a matrix only over the runtime versions and platforms the project supports.
6. Make runs reproducible: pin the runner image and the tool versions, install strictly from the lock file, and pin third-party pipeline steps to a full commit identifier rather than a movable tag.
7. Cache only what is safe: the package manager's download cache, keyed on the lock file's hash. Do not cache build output unless the build tool is designed for it.
8. Apply least privilege:
   - set the pipeline token's permissions to read-only by default and widen them per job;
   - expose secrets only to the jobs and branches that need them, never to runs from untrusted forks;
   - never echo a secret or enable command tracing in a step that uses one.
9. Set a timeout on every job, upload test reports and logs as artifacts on failure, and make each job fail on the first failing command.
10. Validate the file with the CI system's linter or a local runner through `run_command` when one is installed; otherwise check the syntax against the system's documentation with `web_fetch`.
11. Show the user the change. Pushing it, changing repository secrets or settings, and adding deploy or publish steps all need their approval through `ask_user`. After the first run, read the log and fix what differs from the local behaviour.

## Pitfalls

- Do not write logic in the pipeline file that exists nowhere else — nobody can reproduce a failure that only CI can run.
- Never interpolate untrusted text such as a branch name or a change title straight into a shell step — it is a command-injection route.
- Do not pin third-party steps by a movable tag — whoever controls the tag controls a job that holds your secrets.
- Do not make failing checks pass by marking them allowed to fail or by retrying — fix or quarantine the flaky test openly.
- Do not give every job write permissions and all secrets — one compromised dependency then reaches everything.
- Do not cache dependency directories under a key that ignores the lock file — stale packages make results unrepeatable.
