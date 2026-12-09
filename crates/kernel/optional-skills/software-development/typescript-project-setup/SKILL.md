---
name: typescript-project-setup
description: Set up a TypeScript project with strict compiler settings, a lock file, tests and linting.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_directory, write_file, run_command]
---

# TypeScript project setup

Create or repair a TypeScript project so that a fresh checkout installs, type-checks, tests and builds with one script each.

## Procedure

1. Read what exists: `list_directory` on the root, then package.json, any tsconfig file, lock file, lint configuration and the project's guides (AGENTS.md, CLAUDE.md, CONTRIBUTING.md). The lock file present tells you which package manager the project uses; keep it.
2. Ask the user with `ask_user` for what cannot be inferred: where the code runs (a server runtime, a browser through a bundler, or a published library), the minimum runtime version, and the package manager when none is in use.
3. Check the installed runtime and package manager versions with `run_command`. Record the runtime version in the `engines` field and in a version file when the project uses a version manager.
4. Create `src` and a test location with `create_directory`. Write package.json with `write_file`: name, version, the module type, and an entry point or `exports` map for a library.
5. Install TypeScript and the runtime's type definitions as development dependencies with `run_command`, so the compiler version is pinned by the lock file.
6. Write the tsconfig file:
   - `strict` on, plus checks for unchecked indexed access and unused code where the team accepts them;
   - `target`, `module` and module resolution matched to the runtime or bundler chosen in step 2;
   - `rootDir` and `outDir` set, with the output directory in the ignore file;
   - declaration output on for a library.
7. Add scripts to package.json: `build`, `typecheck` (the compiler with no emit), `test`, `lint` and `format`. Every tool is run through a script, so contributors and CI use the same commands.
8. Configure one linter with its TypeScript rule set and one formatter, and make sure their rules do not contradict each other.
9. Add a test runner that understands TypeScript, write one real test for one behaviour, and run `typecheck`, `test`, `lint` and `build` with `run_command` until all pass.
10. Add ignore-file entries for the dependency directory, build output and coverage, and document the scripts in the README or contributor guide.
11. Verify from clean: delete the dependency directory and build output, install strictly from the lock file with the manager's frozen-install command, and run the scripts again.

## Pitfalls

- Do not mix package managers in one project — two lock files drift apart and install different trees.
- Do not start with `strict` off and plan to enable it later — every file written in between adds errors to fix.
- Do not rely on the test runner or bundler to type-check — many strip types without checking them, so keep the separate `typecheck` script.
- Match module settings to the real runtime — code that compiles with the wrong module resolution fails only when it runs.
- Never commit the dependency directory or build output — they are reproducible and enormous.
- Avoid silencing errors with `any` or ignore comments during setup — each one is a hole in the checking the setup exists to provide.
