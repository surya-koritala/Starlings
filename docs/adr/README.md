# Architecture decision records

An architecture decision record (ADR) states one decision that is expensive to
reverse, why it was made, and what it rules out. ADRs live in this directory as
`ADR-NNNN-SHORT-TITLE.md`, numbered in order and never renumbered.

| ADR | Title | Status |
| --- | --- | --- |
| [ADR-0001](ADR-0001-PUBLIC-ABI.md) | JSON service protocol is the public ABI | Accepted |

## When an ADR is required

Write an ADR before merging a change that:

- adds, removes or redefines a public boundary: the wire protocol and its
  version window, the SDK, the CLI's scripted interface, the config file, or the
  on-disk database layout;
- changes a security boundary: the syscall gate's stages or their order,
  capability or approval semantics, sandbox backends, tenancy, or what is
  signed and how it is verified;
- moves a subsystem across the kernel / user-space line, or breaks the Linux
  module mapping in [ARCHITECTURE.md](../ARCHITECTURE.md);
- changes the support, compatibility or deprecation promises in
  [SUPPORT_POLICY.md](../SUPPORT_POLICY.md).

Bug fixes, refactors that keep every boundary, and additive changes that the
protocol rules already allow (a new optional syscall, say) do not need one.

## Lifecycle

1. **Proposed.** Open a pull request that adds the next-numbered file with
   `Status: Proposed`, the context, the decision, the alternatives considered,
   and the consequences. Link the tracking issue. The code that depends on the
   decision may be in the same pull request or a later one.
2. **Accepted** or **Rejected.** The decision is taken in that pull request by
   the people named under "Who approves". The status line and date are updated
   before merge. A rejected ADR may be merged as a record or closed.
3. **Superseded.** A later ADR that replaces a decision says
   `Supersedes: ADR-NNNN`, and the old one's status becomes
   `Superseded by ADR-MMMM` in the same pull request. An accepted ADR's text is
   otherwise not edited, except to fix links.

## Who approves

A maintainer listed in [GOVERNANCE.md](../../GOVERNANCE.md) other than the
author approves an ADR. While the project has a single maintainer, the owner
approves and the pull request stays open for at least three days so others can
comment. A security-boundary ADR also needs the security reviewer named in
`docs/capabilities.toml` (`maturity_approvers`).
