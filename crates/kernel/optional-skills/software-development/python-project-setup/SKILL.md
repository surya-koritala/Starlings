---
name: python-project-setup
description: Set up a Python project with pinned dependencies, an isolated environment, tests and linting.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [create_directory, write_file, run_command]
---

# Python project setup

Create or repair a Python project so that a fresh checkout installs, tests and lints with one documented command each.

## Procedure

1. Read what exists first: `list_directory` on the root, then any pyproject.toml, requirements files, lock file, tool configuration and the project's guides (AGENTS.md, CLAUDE.md, CONTRIBUTING.md). Keep the tools the project already chose.
2. Ask the user with `ask_user` for the choices that cannot be inferred: application or library, minimum Python version, and preferred package manager when none is in use.
3. Check what is installed with `run_command`: the interpreter versions available and the package manager. Do not install a manager or an interpreter system-wide without approval.
4. Lay out the tree with `create_directory`: a `src/<package>` directory for importable code and a `tests` directory beside it. The src layout makes tests run against the installed package rather than the working directory.
5. Write pyproject.toml with `write_file`: the build backend, project name, version, the supported Python range, runtime dependencies, and a separate group for development dependencies.
6. Create an isolated environment inside the project (a `.venv` directory) and install the project in editable mode with its development group through `run_command`. Never install into the system interpreter.
7. Produce a lock file with the chosen manager, so installs are repeatable. For a library, keep the ranges in pyproject.toml loose and lock only the development environment.
8. Configure one formatter and linter, a type checker when the project wants types, and the test runner, all in pyproject.toml rather than scattered files. Start with the default rule sets.
9. Add one real test that imports the package and checks one behaviour, then run the test, lint and type commands with `run_command` until each passes.
10. Add ignore-file entries for the environment directory, caches and build output, and write the install, test and lint commands into the README or the contributor guide.
11. Verify from clean: remove the environment directory, recreate it from the lock file, and run the tests once more.

## Pitfalls

- Do not replace a package manager or layout the project already uses — tooling churn breaks every contributor's setup.
- Never commit the virtual environment or caches — they are machine-specific and large.
- Do not pin a library's runtime dependencies to exact versions — it makes the library impossible to install alongside others.
- Do not leave an application unlocked — a new upstream release then changes behaviour on the next install.
- Keep secrets out of pyproject.toml and committed settings — read them from the environment, and commit only an example file.
- Do not name a module after a standard-library module — the import then resolves to the wrong one.
