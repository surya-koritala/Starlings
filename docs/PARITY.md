# Surface parity

<!-- Generated from each surface's `surface_capabilities()`. Do not edit by hand:
     run `STARLINGS_UPDATE_PARITY=1 cargo test --package integration-tests surface_parity`. -->

What each surface can do. Every column is declared by the surface's own crate and
collected by `tests/src/surface_parity.rs`, which fails when this file is out of date,
when a feature is left undeclared, or when anything short of "yes" has no reason.

`yes` works; `partial` works with the stated gap; `no` is deliberately not offered;
`pending` is not built yet. Features marked † are required of every surface: a surface
without full support must say why. The others are newer kernel features.

The declarations rest on the tests named under each surface. The `starlings` CLI
(with `--orchestrate`), `starlings-server` with the SDK `ThreadClient`, and ACP with a
scripted client were also run against real models on 2026-12-04; what worked and what
failed is in [LIVE_ACCEPTANCE.md](LIVE_ACCEPTANCE.md). The TUI, the desktop app and
`starlings-code` have not been run against a live model.

## Surfaces

- **starlings CLI** (`starlings-cli`): the `starlings` binary: the full-screen chat on a terminal, the line REPL (`--plain` or no terminal), `-c`, pipe, `--conversation`, `--orchestrate`; covered by `crates/cli/tests/chat.rs` and `crates/cli/tests/orchestrate.rs`
- **starlings-code** (`coding-agent`): the `starlings-code` batch job runner; it uses the message stream of the kernel client, not threads and turns
- **TUI** (`starlings-tui`): `starlings-tui`, a wire client of `starlings-server`; covered by the reducer tests in `crates/tui/src/conversation.rs` and `crates/harness-server/tests/tui.rs`
- **desktop** (`tauri-app`): the Tauri app: its chat view drives turns through `start_turn`, `answer_server_request`, `steer_turn` and `interrupt_turn`; covered by `crates/harness-server/tests/desktop.rs` (`DesktopClient` against a real server) and by the Svelte reducer and rendered tests in `crates/tauri-app/ui` against a scripted backend; not run in a desktop window
- **server / SDK** (`starlings-sdk`): `starlings-server` and the Rust SDK (`ThreadClient`); covered by `crates/harness-server/tests/wire.rs`
- **ACP** (`starlings-cli`): `starlings acp`, an Agent Client Protocol agent on stdio; covered by `crates/cli/tests/acp.rs` in process and by `scripts/acp_client_check.py` against acpx, a published ACP client

## Matrix

| Feature | starlings CLI | starlings-code | TUI | desktop | server / SDK | ACP |
|---|---|---|---|---|---|---|
| Streaming † | yes | partial [1] | yes | yes | yes | yes |
| Interrupt † | partial [2] | partial [3] | yes | yes | yes | yes |
| Steering † | partial [4] | no [5] | partial [6] | partial [7] | partial [8] | no [9] |
| User questions † | partial [10] | no [11] | yes | yes | yes | no [12] |
| Tool approvals † | partial [13] | partial [14] | yes | yes | yes | yes |
| Plan mode / orchestrator † | yes | no [15] | partial [16] | yes | yes | partial [17] |
| Sub-agent visibility † | yes | no [18] | yes | yes | yes | yes |
| Memory commands † | partial [19] | no [20] | pending [21] | pending [22] | yes | no [23] |
| Rewind | partial [24] | no [25] | yes | pending [26] | yes | yes |
| Receipts † | partial [27] | no [28] | partial [29] | partial [30] | yes | yes |
| Dry-run | yes | no [31] | yes | pending [32] | yes | yes |
| Computer/browser control visibility | partial [33] | pending [34] | pending [35] | pending [36] | pending [37] | partial [38] |
| Skills | partial [39] | no [40] | partial [41] | pending [42] | partial [43] | partial [44] |
| Session approval rules | partial [45] | pending [46] | partial [47] | partial [48] | yes | partial [49] |
| Context compaction | partial [50] | partial [51] | partial [52] | partial [53] | yes | partial [54] |

## Notes

1. **Streaming — starlings-code** (partial): consumes the kernel message stream for its own journal; it does not show typed turn items
2. **Interrupt — starlings CLI** (partial): Esc or Ctrl-C in the chat, Ctrl-C in the line REPL; a headless run is stopped by ending the process
3. **Interrupt — starlings-code** (partial): Ctrl-C cancels the job, and a job can pause at a durable boundary; there is no turn interrupt
4. **Steering — starlings CLI** (partial): in the chat, a line typed while a direct turn runs joins it (a turn that does not take it gets the line next); the line REPL reads input only between turns
5. **Steering — starlings-code** (no): a job runs from a fixed task contract and takes no input while it runs
6. **Steering — TUI** (partial): direct turns only, as on the server
7. **Steering — desktop** (partial): direct turns only, as on the server
8. **Steering — server / SDK** (partial): direct turns only; an orchestrated turn takes feedback at its plan approval
9. **Steering — ACP** (no): ACP protocol version 1 has no way to add input to a running prompt
10. **User questions — starlings CLI** (partial): interactive clients only; a headless run declares that nobody can answer and the turn proceeds unanswered
11. **User questions — starlings-code** (no): a batch job has nobody to ask; the task contract is the only input
12. **User questions — ACP** (no): ACP protocol version 1 has no free-text question to the user; the turn proceeds unanswered
13. **Tool approvals — starlings CLI** (partial): interactive clients only (y once, s session rule, n deny); a headless run is never asked and the call is refused, as before
14. **Tool approvals — starlings-code** (partial): it grants the approval for its own registered test tool as the operator of the job; other calls that need approval are refused
15. **Plan mode / orchestrator — starlings-code** (no): it follows its own prepare, candidate and test workflow rather than the orchestrator
16. **Plan mode / orchestrator — TUI** (partial): plans and reports are shown and decided in the conversation view; session files are not browsable
17. **Plan mode / orchestrator — ACP** (partial): a plan can be allowed or rejected through a permission request; asking for changes cannot be expressed
18. **Sub-agent visibility — starlings-code** (no): it creates no sub-agents
19. **Memory commands — starlings CLI** (partial): `/memory` lists, shows, pins and forgets what the agent remembers in the interactive clients; editing and exporting is `starlingsctl memory`
20. **Memory commands — starlings-code** (no): memory is managed with `starlingsctl memory`
21. **Memory commands — TUI** (pending): no memory view; use `starlingsctl memory`
22. **Memory commands — desktop** (pending): no memory commands in the desktop backend
23. **Memory commands — ACP** (no): ACP has no memory operations; use `starlingsctl memory`
24. **Rewind — starlings CLI** (partial): `/checkpoints`, `/rewind`, `/undo` and `/retry` in the interactive clients; there is no headless flag
25. **Rewind — starlings-code** (no): a job has no conversation thread to rewind; each candidate is its own branch, kept or discarded by the job's tests
26. **Rewind — desktop** (pending): the conversation protocol has `thread_checkpoints_list`, `thread_rewind` and `thread_undo` and the SDK calls them, but this surface does not yet
27. **Receipts — starlings CLI** (partial): `/receipt [ID]` shows a turn's verified receipt with its sub-agents' and verifiers'; a headless run reports the receipt id with `--output json`; listing and offline verification are `starlingsctl receipt`
28. **Receipts — starlings-code** (no): receipts are listed and verified with `starlingsctl receipts`
29. **Receipts — TUI** (partial): a turn's receipt id is shown; listing and verifying is `starlingsctl receipts`
30. **Receipts — desktop** (partial): a turn's receipt id is shown in the chat view; there is no list or verify view
31. **Dry-run — starlings-code** (no): a job's edits are JSON proposals the job applies itself, not tool calls the gate could judge without running
32. **Dry-run — desktop** (pending): the conversation protocol has `turn_start` with `dry_run` and `thread_dry_run_tool`, but this surface does not call them yet
33. **Computer/browser control visibility — starlings CLI** (partial): in a build with the `browser` feature and `[browser] enabled`, browser tool calls are shown as tool-call lines; the action class, snapshots and screenshots are not shown
34. **Computer/browser control visibility — starlings-code** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
35. **Computer/browser control visibility — TUI** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
36. **Computer/browser control visibility — desktop** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
37. **Computer/browser control visibility — server / SDK** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
38. **Computer/browser control visibility — ACP** (partial): in a build with the `browser` feature and `[browser] enabled`, browser tool calls are sent as tool calls of kind `other`; the action class, snapshots and screenshots are not sent
39. **Skills — starlings CLI** (partial): the model loads enabled skills through the `skill` and `skill_read` tools and the calls are shown like any tool call; listing, installing and enabling are `starlingsctl skill` commands; not exercised through this surface's own tests
40. **Skills — starlings-code** (no): the job refuses any model tool call, so a model cannot load a skill; skills are managed with `starlingsctl skill`
41. **Skills — TUI** (partial): skills that apply to a thread are listed and enabled or disabled over the wire (`thread_skills_list`, `thread_skill_set`), and the model loads enabled ones through the `skill` tools; installing, signing and trusting are `starlingsctl skill` commands on the local store
42. **Skills — desktop** (pending): the conversation protocol has `thread_skills_list` and `thread_skill_set`, but this surface does not call them yet
43. **Skills — server / SDK** (partial): skills that apply to a thread are listed and enabled or disabled over the wire (`thread_skills_list`, `thread_skill_set`), and the model loads enabled ones through the `skill` tools; installing, signing and trusting are `starlingsctl skill` commands on the local store
44. **Skills — ACP** (partial): `/skills` lists the skills that apply to the session and `/skill enable|disable` switches one (announced with `available_commands_update`); the model loads enabled skills through the `skill` tools; installing is `starlingsctl skill`
45. **Session approval rules — starlings CLI** (partial): the chat's `s` installs the rule the server suggests and the REPL's `[s]ession rule` takes an editable prefix; listing and revoking rules is a wire operation neither exposes
46. **Session approval rules — starlings-code** (pending): the kernel and the wire support session approval rules (`approve_session`, `approval_rules_list`, `approval_rule_revoke`), but this surface offers only allow-once
47. **Session approval rules — TUI** (partial): `s` at an approval prompt installs the rule the server suggests; the prefix cannot be edited and rules are not listed in the TUI
48. **Session approval rules — desktop** (partial): "Allow for this session" installs the rule the server suggests; the prefix cannot be edited and rules are not listed or revoked
49. **Session approval rules — ACP** (partial): "Allow for this session" (`allow_always`) installs the rule the server suggests; the prefix cannot be edited and rules are not listed or revoked
50. **Context compaction — starlings CLI** (partial): automatic compaction on every turn and `/compress [focus]` (also `/compact`) in the interactive clients; there is no headless flag
51. **Context compaction — starlings-code** (partial): automatic compaction applies to its kernel turns; a batch job has no command to compact by hand
52. **Context compaction — TUI** (partial): automatic compaction is shown as a note in the conversation view; the TUI has no `/compact` command, so compacting by hand is `thread_compact` through the SDK
53. **Context compaction — desktop** (partial): automatic compaction is shown as a note in the chat view; no desktop command calls `thread_compact`
54. **Context compaction — ACP** (partial): automatic compaction applies to its turns; `starlings acp` has no `/compact` command, so there is no compacting by hand
