---
name: smart-contract-review
description: Review smart contract source for common vulnerability classes and report findings by severity.
license: Apache-2.0
metadata:
  version: "1.0.0"
starlings:
  tools: [write_file, run_command]
---

# Smart contract review

Read a smart contract for security faults and report each with its location, impact and a suggested fix, without touching any live network.

## Procedure

1. Fix the scope with `ask_user`: the repository and commit, the contracts in scope, the chain and compiler version, and the intended behaviour from the specification or documentation.
2. Read the project's convention files (AGENTS.md, CLAUDE.md, CONTRIBUTING.md) and build and run the existing tests locally with `run_command`. Note the coverage.
3. Map the system with `grep` and `read_file`: each contract's role, the roles and privileges, the external and public functions, where value enters and leaves, and every external call.
4. Write down the invariants that must always hold, such as total balances equal total supply or only the owner can pause.
5. Check access control: every state-changing function has the right restriction, initializers can run only once, and privileged roles and their transfer are safe.
6. Check external interactions: state is updated before external calls, reentrancy is guarded, return values of calls and token transfers are checked, and no logic assumes a token behaves in the standard way.
7. Check arithmetic and accounting: rounding direction, precision loss from dividing before multiplying, unchecked blocks, and unit or decimal mismatches.
8. Check the dependence on external data: price oracles that can be manipulated within one transaction, block time used for randomness, and transaction ordering that an observer can exploit.
9. Check denial of service and upgradeability: unbounded loops, a single failing recipient blocking others, storage layout across upgrades, and delegate calls to changeable targets.
10. Run the static analysers the project already has through `run_command`, and confirm each reported item by reading the code. For a suspected fault, write a failing test with `write_file` on a local test chain.
11. Write the report with `write_file`: for each finding the severity, location, description, the scenario that exploits it, and a recommended fix; then the scope, the method and what was not reviewed.

## Pitfalls

- Never deploy, send transactions, sign or use private keys — review is read-only and any on-chain action moves real value irreversibly.
- This is a review and not a guarantee or an investment opinion — say plainly that unreviewed and undiscovered faults may remain.
- Do not report a tool's output unconfirmed — analysers produce many false positives and miss logic faults.
- Report findings privately to the user or project — publishing an unpatched fault invites an attack on live funds.
- Do not test against a live network or a fork of other people's funds with real keys — use a local chain.
- Review the exact commit that will be deployed — a later change voids the review.
