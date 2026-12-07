## What this changes

## Why

Closes #

## Checklist

- [ ] `CHANGELOG.md` has an entry under `## [Unreleased]`, in the right group,
      ending with this PR's number, or this PR ships no user-visible change and
      says so here (RELEASING.md, "The discipline").
- [ ] Commits follow Conventional Commits.
- [ ] `cargo fmt --all -- --check` and
      `cargo clippy --workspace --exclude tauri-app --all-targets -- -D warnings` pass.
- [ ] Tests for the change are added or updated, and the tests I ran are listed below.
- [ ] Docs that describe the changed behaviour are updated; no doc claims a
      maturity above its row in `docs/capabilities.toml`.
- [ ] A change to a public or security boundary links its ADR (docs/adr/README.md).

## Tests run
