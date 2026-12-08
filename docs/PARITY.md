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
- **gateway** (`starlings-gateway`): `starlings gateway`: Telegram, Discord, Slack and email chats as threads; covered by `crates/gateway/tests/platforms.rs` against local mocks of each platform's API

## Matrix

| Feature | starlings CLI | starlings-code | TUI | desktop | server / SDK | ACP | gateway |
|---|---|---|---|---|---|---|---|
| Streaming † | yes | partial [1] | yes | yes | yes | yes | partial [2] |
| Interrupt † | partial [3] | partial [4] | yes | yes | yes | yes | partial [5] |
| Steering † | partial [6] | no [7] | partial [8] | partial [9] | partial [10] | no [11] | partial [12] |
| User questions † | partial [13] | no [14] | yes | yes | yes | no [15] | partial [16] |
| Tool approvals † | partial [17] | partial [18] | yes | yes | yes | yes | partial [19] |
| Plan mode / orchestrator † | yes | no [20] | partial [21] | yes | yes | partial [22] | no [23] |
| Sub-agent visibility † | yes | no [24] | yes | yes | yes | yes | no [25] |
| Memory commands † | partial [26] | no [27] | pending [28] | pending [29] | yes | no [30] | no [31] |
| Rewind | partial [32] | no [33] | yes | pending [34] | yes | yes | pending [35] |
| Receipts † | partial [36] | no [37] | partial [38] | partial [39] | yes | yes | no [40] |
| Dry-run | yes | no [41] | yes | pending [42] | yes | yes | pending [43] |
| Computer/browser control visibility | partial [44] | pending [45] | pending [46] | pending [47] | pending [48] | partial [49] | no [50] |
| Skills | partial [51] | no [52] | partial [53] | pending [54] | partial [55] | partial [56] | partial [57] |
| Session approval rules | partial [58] | pending [59] | partial [60] | partial [61] | yes | partial [62] | no [63] |
| Context compaction | partial [64] | partial [65] | partial [66] | partial [67] | yes | partial [68] | partial [69] |

## Notes

1. **Streaming — starlings-code** (partial): consumes the kernel message stream for its own journal; it does not show typed turn items
2. **Streaming — gateway** (partial): Telegram, Discord and Slack show the answer as edits of one message; email sends it when it is complete
3. **Interrupt — starlings CLI** (partial): Esc or Ctrl-C in the chat, Ctrl-C in the line REPL; a headless run is stopped by ending the process
4. **Interrupt — starlings-code** (partial): Ctrl-C cancels the job, and a job can pause at a durable boundary; there is no turn interrupt
5. **Interrupt — gateway** (partial): `/stop` in the chat
6. **Steering — starlings CLI** (partial): in the chat, a line typed while a direct turn runs joins it (a turn that does not take it gets the line next); the line REPL reads input only between turns
7. **Steering — starlings-code** (no): a job runs from a fixed task contract and takes no input while it runs
8. **Steering — TUI** (partial): direct turns only, as on the server
9. **Steering — desktop** (partial): direct turns only, as on the server
10. **Steering — server / SDK** (partial): direct turns only; an orchestrated turn takes feedback at its plan approval
11. **Steering — ACP** (no): ACP protocol version 1 has no way to add input to a running prompt
12. **Steering — gateway** (partial): a message sent while a direct turn runs joins it; one the turn cannot take is answered with a note
13. **User questions — starlings CLI** (partial): interactive clients only; a headless run declares that nobody can answer and the turn proceeds unanswered
14. **User questions — starlings-code** (no): a batch job has nobody to ask; the task contract is the only input
15. **User questions — ACP** (no): ACP protocol version 1 has no free-text question to the user; the turn proceeds unanswered
16. **User questions — gateway** (partial): answered by the paired owner with a choice button or a typed reply
17. **Tool approvals — starlings CLI** (partial): interactive clients only (y once, s session rule, n deny); a headless run is never asked and the call is refused, as before
18. **Tool approvals — starlings-code** (partial): it grants the approval for its own registered test tool as the operator of the job; other calls that need approval are refused
19. **Tool approvals — gateway** (partial): Approve and Deny buttons, or a typed approve or deny (with a one-time token by email); only the paired owner's answer is accepted
20. **Plan mode / orchestrator — starlings-code** (no): it follows its own prepare, candidate and test workflow rather than the orchestrator
21. **Plan mode / orchestrator — TUI** (partial): plans and reports are shown and decided in the conversation view; session files are not browsable
22. **Plan mode / orchestrator — ACP** (partial): a plan can be allowed or rejected through a permission request; asking for changes cannot be expressed
23. **Plan mode / orchestrator — gateway** (no): chat turns are direct; plans are approved in the interactive clients
24. **Sub-agent visibility — starlings-code** (no): it creates no sub-agents
25. **Sub-agent visibility — gateway** (no): only the agent's own tool calls are shown, as a status while no text has arrived
26. **Memory commands — starlings CLI** (partial): `/memory` lists, shows, pins and forgets what the agent remembers in the interactive clients; editing and exporting is `starlingsctl memory`
27. **Memory commands — starlings-code** (no): memory is managed with `starlingsctl memory`
28. **Memory commands — TUI** (pending): no memory view; use `starlingsctl memory`
29. **Memory commands — desktop** (pending): no memory commands in the desktop backend
30. **Memory commands — ACP** (no): ACP has no memory operations; use `starlingsctl memory`
31. **Memory commands — gateway** (no): there are no memory commands in a chat; use `starlings` or `starlingsctl memory`
32. **Rewind — starlings CLI** (partial): `/checkpoints`, `/rewind`, `/undo` and `/retry` in the interactive clients; there is no headless flag
33. **Rewind — starlings-code** (no): a job has no conversation thread to rewind; each candidate is its own branch, kept or discarded by the job's tests
34. **Rewind — desktop** (pending): the conversation protocol has `thread_checkpoints_list`, `thread_rewind` and `thread_undo` and the SDK calls them, but this surface does not yet
35. **Rewind — gateway** (pending): the conversation protocol has `thread_checkpoints_list`, `thread_rewind` and `thread_undo` and the SDK calls them, but this surface does not yet
36. **Receipts — starlings CLI** (partial): `/receipt [ID]` shows a turn's verified receipt with its sub-agents' and verifiers'; a headless run reports the receipt id with `--output json`; listing and offline verification are `starlingsctl receipt`
37. **Receipts — starlings-code** (no): receipts are listed and verified with `starlingsctl receipts`
38. **Receipts — TUI** (partial): a turn's receipt id is shown; listing and verifying is `starlingsctl receipts`
39. **Receipts — desktop** (partial): a turn's receipt id is shown in the chat view; there is no list or verify view
40. **Receipts — gateway** (no): receipts are written for every turn but not shown in a chat; read them with `starlingsctl receipt`
41. **Dry-run — starlings-code** (no): a job's edits are JSON proposals the job applies itself, not tool calls the gate could judge without running
42. **Dry-run — desktop** (pending): the conversation protocol has `turn_start` with `dry_run` and `thread_dry_run_tool`, but this surface does not call them yet
43. **Dry-run — gateway** (pending): the conversation protocol has `turn_start` with `dry_run` and `thread_dry_run_tool`, but this surface does not call them yet
44. **Computer/browser control visibility — starlings CLI** (partial): in a build with the `browser` feature and `[browser] enabled`, browser tool calls are shown as tool-call lines; the action class, snapshots and screenshots are not shown
45. **Computer/browser control visibility — starlings-code** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
46. **Computer/browser control visibility — TUI** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
47. **Computer/browser control visibility — desktop** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
48. **Computer/browser control visibility — server / SDK** (pending): `starlings-server` installs no browser driver, so browser tools are unavailable to wire clients
49. **Computer/browser control visibility — ACP** (partial): in a build with the `browser` feature and `[browser] enabled`, browser tool calls are sent as tool calls of kind `other`; the action class, snapshots and screenshots are not sent
50. **Computer/browser control visibility — gateway** (no): browser and desktop calls appear only as a status line
51. **Skills — starlings CLI** (partial): the model loads enabled skills through the `skill` and `skill_read` tools and the calls are shown like any tool call; listing, installing and enabling are `starlingsctl skill` commands; not exercised through this surface's own tests
52. **Skills — starlings-code** (no): the job refuses any model tool call, so a model cannot load a skill; skills are managed with `starlingsctl skill`
53. **Skills — TUI** (partial): skills that apply to a thread are listed and enabled or disabled over the wire (`thread_skills_list`, `thread_skill_set`), and the model loads enabled ones through the `skill` tools; installing, signing and trusting are `starlingsctl skill` commands on the local store
54. **Skills — desktop** (pending): the conversation protocol has `thread_skills_list` and `thread_skill_set`, but this surface does not call them yet
55. **Skills — server / SDK** (partial): skills that apply to a thread are listed and enabled or disabled over the wire (`thread_skills_list`, `thread_skill_set`), and the model loads enabled ones through the `skill` tools; installing, signing and trusting are `starlingsctl skill` commands on the local store
56. **Skills — ACP** (partial): `/skills` lists the skills that apply to the session and `/skill enable|disable` switches one (announced with `available_commands_update`); the model loads enabled skills through the `skill` tools; installing is `starlingsctl skill`
57. **Skills — gateway** (partial): the model loads enabled skills through the `skill` and `skill_read` tools and the calls are shown like any tool call; listing, installing and enabling are `starlingsctl skill` commands; not exercised through this surface's own tests
58. **Session approval rules — starlings CLI** (partial): the chat's `s` installs the rule the server suggests and the REPL's `[s]ession rule` takes an editable prefix; listing and revoking rules is a wire operation neither exposes
59. **Session approval rules — starlings-code** (pending): the kernel and the wire support session approval rules (`approve_session`, `approval_rules_list`, `approval_rule_revoke`), but this surface offers only allow-once
60. **Session approval rules — TUI** (partial): `s` at an approval prompt installs the rule the server suggests; the prefix cannot be edited and rules are not listed in the TUI
61. **Session approval rules — desktop** (partial): "Allow for this session" installs the rule the server suggests; the prefix cannot be edited and rules are not listed or revoked
62. **Session approval rules — ACP** (partial): "Allow for this session" (`allow_always`) installs the rule the server suggests; the prefix cannot be edited and rules are not listed or revoked
63. **Session approval rules — gateway** (no): a chat approves one call at a time; session rules are offered in the interactive clients
64. **Context compaction — starlings CLI** (partial): automatic compaction on every turn and `/compress [focus]` (also `/compact`) in the interactive clients; there is no headless flag
65. **Context compaction — starlings-code** (partial): automatic compaction applies to its kernel turns; a batch job has no command to compact by hand
66. **Context compaction — TUI** (partial): automatic compaction is shown as a note in the conversation view; the TUI has no `/compact` command, so compacting by hand is `thread_compact` through the SDK
67. **Context compaction — desktop** (partial): automatic compaction is shown as a note in the chat view; no desktop command calls `thread_compact`
68. **Context compaction — ACP** (partial): automatic compaction applies to its turns; `starlings acp` has no `/compact` command, so there is no compacting by hand
69. **Context compaction — gateway** (partial): automatic compaction applies to its turns; there is no command for it in a chat
