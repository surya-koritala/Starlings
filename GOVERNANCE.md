# Governance

Starlings is a small project. This page says who decides what, and how that
changes as the project grows.

## Roles

- **Owner.** Holds the GitHub repository's admin rights and the release
  secrets, and has the final say when maintainers disagree (see "Tie-breaks").
- **Maintainers.** Review and merge pull requests, triage issues and security
  reports, accept ADRs ([docs/adr](docs/adr/README.md)), and cut releases
  ([RELEASING.md](RELEASING.md)).
- **Contributors.** Anyone who opens an issue or a pull request under
  [CONTRIBUTING.md](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md).

## Maintainers

| GitHub account | Role | Since |
| --- | --- | --- |
| surya-koritala | Owner and maintainer | 2025 |

A second maintainer with a separate GitHub identity is being recruited; until
then there is no second maintainer to review the owner's own changes, and the
merge policy below still applies.

## Decisions

- **Day-to-day changes** are decided in the pull request under the merge policy
  in [RELEASING.md](RELEASING.md#repository-merge-policy): an approving review,
  resolved conversations and the green `Required release gates` status.
- **Architecture decisions** follow the ADR process in
  [docs/adr/README.md](docs/adr/README.md).
- **Releases** are cut by a maintainer under [RELEASING.md](RELEASING.md).
- **Support, compatibility and deprecation promises** in
  [docs/SUPPORT_POLICY.md](docs/SUPPORT_POLICY.md) and the security policy in
  [SECURITY.md](SECURITY.md) change only with the owner's approval.

## Becoming a maintainer

A contributor becomes a maintainer when an existing maintainer nominates them in
a GitHub issue, they have had several substantial pull requests merged, and no
maintainer objects within seven days. The owner grants the repository rights and
adds them to the table above.

## Removing a maintainer

A maintainer may step down at any time. A maintainer who has been inactive for
six months, or who breaks the code of conduct, may be removed by the other
maintainers; the owner records the change in the table above and revokes the
rights. Release and signing secrets are rotated when anyone who could read them
leaves.

## Tie-breaks

With two maintainers, a disagreement that the pull request discussion does not
settle is decided by the owner, who records the reason in the pull request.
With three or more, a simple majority of maintainers decides and the owner
breaks a tie.
