---
name: dockerfile-authoring
description: Write a small, cache-friendly, non-root container image definition and verify it builds and runs.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Dockerfile authoring

Write an image definition that builds repeatably, stays small, carries no secrets and runs as an unprivileged user.

## Procedure

1. Learn what the image must run: read the project's manifest, lock file, start command and guides (AGENTS.md, CONTRIBUTING.md) with `read_file`, and look for an existing Dockerfile or ignore file with `glob` to extend rather than replace.
2. Choose the base image for the language runtime the project pins. Use an official image, a specific version tag rather than a floating one, and a slim variant unless a needed system library rules it out.
3. Write a `.dockerignore` file with `write_file` before the Dockerfile: version-control data, dependency directories, build output, local environment files, credentials and test data. This keeps the build context small and secrets out of it.
4. Use a multi-stage build when the project compiles or bundles: one stage with compilers and development dependencies, and a final stage that receives only the built output and runtime dependencies.
5. Order instructions from least to most frequently changing, so the cache is reused:
   - system packages first, installed and cleaned up in the same layer;
   - then the dependency manifest and lock file alone, followed by the dependency install;
   - then the application source.
6. Install dependencies strictly from the lock file with the package manager's frozen or locked mode.
7. Create a dedicated user and group, give it ownership of only the directories the application writes to, and switch to it before the start command.
8. Set the start command in the exec (list) form so that signals reach the application process. Declare the port it listens on, and add a health check when the platform that runs the image uses one.
9. Build with `run_command` and read the output for warnings. Run the container locally, confirm the application starts and answers, and confirm the user inside is not root.
10. Inspect the result: check the image size and the layer history for anything large or unexpected, and confirm that no secret appears in the history or the build arguments.
11. Run a linter for image definitions and a vulnerability scanner over the image when they are installed, and report their findings. Pushing the image to a registry needs the user's approval through `ask_user`.

## Pitfalls

- Never pass a secret through a build argument, an environment instruction or a copied file — it stays readable in the image layers; use the build tool's secret mount.
- Do not use a floating tag such as the latest one for the base image — the same file then builds a different image next month.
- Do not copy the whole source tree before installing dependencies — every source edit then reinstalls everything.
- Do not delete files in a later layer to save space — the earlier layer still contains them.
- Do not run the application as root — a process escape then starts with full privileges in the container.
- Do not use the shell form for the start command — the shell swallows the stop signal and the container is killed after the timeout.
