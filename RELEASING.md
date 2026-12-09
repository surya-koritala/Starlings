# Releasing

How we tag what we ship, and how we keep building the right thing and testing it
often. The goal: every feature that lands is traceable to a versioned release,
and every release re-proves the product actually does its one job.

## Versioning

[Semantic Versioning](https://semver.org/). While pre-1.0:

- **`0.x.0` (minor)** — a shipped *feature batch* (the unit we cut releases at).
- **`0.x.y` (patch)** — fixes / hardening with no new surface.
- **`1.0.0`** — when the wire API (`syscall_server` protocol + SDK) carries a
  stability promise (see "Toward a stable API" below).

All workspace crates share one version number; bump them together.

## The discipline (per PR)

1. **Every PR adds a `CHANGELOG.md` entry under `## [Unreleased]`**, in the right
   group (Kernel/SDK/Providers/Scheduling/Memory/Security/Persistence/IPC/…),
   ending with its PR number. If a PR ships no user-visible change, say so in the
   PR body instead — don't pad the changelog.
2. **The `Required release gates` status must be green** before merge. It
   aggregates formatting, warning-free Rust/docs/desktop/frontend builds,
   deterministic tests on Linux/macOS/Windows, dependency policy, global and
   subsystem coverage floors, capability claims, and container startup,
   non-root, health, and persistence checks. Run `./scripts/ci-local.sh` for
   the host-compatible subset before pushing.
3. Keep the change mapped to a **roadmap item / the product wedge**. If a change
   doesn't serve *governed multi-agent execution* (or the product-shell that
   makes it adoptable), question whether it belongs now.

## Cutting a release

1. Pick the version per the rules above.
2. In `CHANGELOG.md`, move the `## [Unreleased]` content into a new
   `## [X.Y.Z] - YYYY-MM-DD` section (leave a fresh empty `Unreleased`).
3. Bump the version in every workspace crate and the exact `version =
   "=X.Y.Z"` constraint on each internal path dependency (including
   `fuzz/Cargo.toml`); run `cargo build` and
   `cargo build --manifest-path fuzz/Cargo.toml` so both lockfiles update.
4. Open a `chore/release-vX.Y.Z` PR; merge once green.
5. Create a signed, annotated tag for the merged commit, verify it locally, and
   push it. Project policy treats published tags as immutable: never move or
   recreate one:
   ```bash
   git checkout main && git pull
   git tag -s vX.Y.Z -m "Starlings vX.Y.Z"
   git tag -v vX.Y.Z
   git push origin vX.Y.Z
   ```
6. The [`release` workflow](.github/workflows/release.yml) takes over — see below.

### Preview builds

A preview build gives users installable, verified binaries of the current line
before a stable release. Tag it `vX.Y.Z-preview.N` and cut it exactly like a
stable release (steps 1 to 6 above, with `X.Y.Z-preview.N` as the version: every
crate and UI version equal to it, and a `## [X.Y.Z-preview.N] - YYYY-MM-DD`
changelog section). Semantic versioning orders `X.Y.Z-preview.N` before
`X.Y.Z-rc.N` and both before `X.Y.Z`.

The tag runs the same [`release` workflow](.github/workflows/release.yml) with
every gate listed under [What a release must prove](#what-a-release-must-prove-the-gate):
full required CI, governed-execution acceptance, byte-for-byte reproducible
binaries for every platform in
[SUPPORTED_PLATFORMS.md](docs/SUPPORTED_PLATFORMS.md), container
qualification, SBOMs, license files, release evidence, Sigstore signatures, GitHub
build provenance and the installer check on every platform. Only three things
differ, all in the workflow:

- desktop installers are never built or published, whatever
  `DESKTOP_ASSETS_QUALIFIED` says, and `scripts/verify_release_assets.py --preview`
  fails if any appear;
- the GitHub release is a **prerelease** titled `vX.Y.Z-preview.N (preview)`, is
  never marked latest, and its notes open with a preview label stating that it is
  not a stable release and carries none of the production qualification in
  [docs/LINUX_CLI_RC.md](docs/LINUX_CLI_RC.md);
- the container images get the moving tag `preview` instead of `latest`.

Users install previews with the installer's preview channel
(`install.sh --channel preview`, `starlings update --channel preview`; see
[docs/INSTALL.md](docs/INSTALL.md#channels)). The workflow rejects any other tag
shape: only `vX.Y.Z` and `vX.Y.Z-preview.N` publish here, and `vX.Y.Z-rc.N`
belongs to the restricted workflow below.

### Restricted Linux CLI release candidates

An exact `vX.Y.Z-rc.N` tag is intentionally routed to
[`linux-cli-rc.yml`](.github/workflows/linux-cli-rc.yml), not the stable
all-platform workflow. The tag must still be signed and annotated, every
workspace/UI version must equal `X.Y.Z-rc.N`, the changelog must have one
matching section, and `Unreleased` must be empty. The tag workflow resolves the
exact annotated tag object through GitHub's API and rejects it unless GitHub
reports a verified cryptographic signature bound to the exact source commit.

That tag workflow retains a signed candidate bundle only after reproducible
Ubuntu 22.04 x86_64 binaries are signed and attested, then exercised from the
final archive through verified TLS/authentication, released-schema upgrade,
encrypted storage, governed agent creation, clean restart, signed/anchored
backup, tamper rejection, missing-key rejection, and fresh-host recovery with
enforcement re-armed. It does **not** publish a GitHub prerelease. The separate
protected Phase 1 promotion workflow publishes the prerelease only after the
exact candidate also has eligible provider/model, remote-storage, destructive
storage, external-deletion, 24-hour soak, release-SLO, human game-day, campaign
provenance, and independent-review evidence. Missing or mixed evidence fails
closed. See the [restricted Linux CLI RC operator
guide](docs/LINUX_CLI_RC.md).

This restricted prerelease is not a stable all-platform release and does not
waive the external provider/model, remote-storage, 24-hour soak, game-day,
desktop, distributed-control-plane, or independent-review gates.

## What a release must prove (the gate)

The [supported platform and installation evidence matrix](docs/SUPPORTED_PLATFORMS.md)
defines candidate OS floors, architectures, exact artifact names, dependencies,
and native verification. Its CI drift check must pass before release qualification.

Before tagging, manually dispatch `.github/workflows/release.yml` on the release
branch (set `desktop_assets` to also build the desktop installers). This
qualification mode creates the complete signed evidence bundle but cannot publish
a GitHub Release. A `v*` tag runs the same workflow and **publishes only if all
of these pass** against the exact tagged commit:

1. **Full required CI** — the same release-blocking workflow used by protected
   pull requests, including all three operating systems and the desktop,
   frontend, supply-chain, coverage, and container gates.
2. **Wedge acceptance** — the keyless `governance-demo` runs: violators are
   contained and audited, compliant agents keep working. If the product's one
   job regresses, the release is blocked.
3. **Reproducible platform binaries** — Linux, macOS, and Windows CLI, server,
   and TUI binaries are built twice in isolated target directories and must be
   byte-for-byte identical before deterministic archives are accepted.
4. **Container qualification** — the pinned-base, non-root `starlings-server` image
   builds, boots, answers a real `{"op":"node_info"}` syscall round-trip, and
   retains kernel agent storage across restart.
5. **Supply-chain evidence** — each platform archive has a CycloneDX SBOM, the
   container has an SPDX SBOM, every asset appears in `SHA256SUMS`, and assets
   are keyless-signed with Sigstore and covered by GitHub build provenance.
6. **License files** — every CLI archive, desktop bundle and container image
   carries `LICENSE`, `NOTICE` and a generated `THIRD-PARTY-LICENSES.txt`
   (`scripts/build_third_party_licenses.py`); `scripts/verify_release_assets.py`
   fails the run if an archive lacks one.
7. **Release evidence** — `scripts/build_release_evidence.py` renders
   `RELEASE-EVIDENCE.md` from the tagged tree: changelog, compatibility window and
   protocol fixture diff, migration sources, rollback, known limitations,
   checksums/signatures, SBOMs, provenance, and the SHA-256 of any qualification
   report bound to the commit. A missing source fails the run.
8. **Installer check** — on each platform's native runner, the release's own
   `install.sh` or `install.ps1` installs the final archive from the assembled
   bundle with the checksum, Sigstore signature and GitHub provenance all
   required, `starlings --version` must report the tag, and `starlings uninstall`
   must remove it. The installers are release assets, signed like the rest.
9. **Desktop installers, when switched on** — Linux Debian/AppImage, macOS DMG,
   and Windows MSI/NSIS/MSIX installers build from the production frontend on their
   native platform, are Developer ID signed and notarized or Authenticode signed
   (a tag fails when a signing secret is missing, see
   [native signing](docs/DESKTOP_DISTRIBUTION.md#native-signing)), carry a
   CycloneDX SBOM, and enter the same checksum, Sigstore, and provenance bundle. A tag includes them only when
   `DESKTOP_ASSETS_QUALIFIED` is `true` and `scripts/verify_desktop_publication.py`
   finds native-signing, notarization, clean-host lifecycle and platform-matrix
   evidence for the exact commit (see
   [desktop distribution](docs/DESKTOP_DISTRIBUTION.md#fail-closed-publication)).
   A failed desktop job blocks the release; a desktop set that is switched off
   does not.

Only then does the workflow create a draft GitHub Release whose notes are the
matching `CHANGELOG.md` section plus a list of any omitted asset classes, check
the uploaded asset list with `scripts/verify_release_assets.py` (an empty or
incomplete release fails), and publish it. Verify a downloaded release with:

```bash
sha256sum --check SHA256SUMS
cosign verify-blob \
  --bundle starlings-vX.Y.Z-x86_64-unknown-linux-gnu.zip.sigstore.json \
  --certificate-identity https://github.com/surya-koritala/Starlings/.github/workflows/release.yml@refs/tags/vX.Y.Z \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  starlings-vX.Y.Z-x86_64-unknown-linux-gnu.zip
gh attestation verify starlings-vX.Y.Z-x86_64-unknown-linux-gnu.zip \
  --repo surya-koritala/Starlings
unzip -l starlings-vX.Y.Z-x86_64-unknown-linux-gnu.zip | grep -E 'LICENSE|NOTICE|THIRD-PARTY'
```

Releases `v0.1.0` to `v0.3.0` predate this workflow and have no assets;
`scripts/backfill_release_evidence.sh --upload` attaches a backfilled
`RELEASE-EVIDENCE.md` to each, stating what was and was not proven at the time.

This is how "are we building the right product?" gets enforced mechanically: a
release that can't contain a rogue agent or boot a server doesn't ship.

Stable public tags publish the CLI archives, container images and supply-chain
assets now; desktop installers join a release only through the evidence check
above. Preview tags publish the same assets, without desktop installers, as a
labelled prerelease. Restricted `vX.Y.Z-rc.N` tags use the separately scoped
Linux CLI prerelease gate above. See [desktop distribution](docs/DESKTOP_DISTRIBUTION.md).

## After 1.0

From `1.0.0` on, the rules in [docs/SUPPORT_POLICY.md](docs/SUPPORT_POLICY.md)
replace the pre-1.0 rules in this file wherever they differ (the values are
maintainer decisions still marked as proposed there):

- **Versioning.** A wire-breaking, CLI-breaking or config-breaking change needs
  a major version. A minor release may add and deprecate, never remove.
- **Support.** The support window of the 1.0 line is 18 months of bug and
  security fixes and 24 months of security fixes, from the v1.0.0 release date;
  the supported versions table in `SECURITY.md` and `docs/SUPPORT_POLICY.md` is
  updated in the release pull request.
- **Protocol window.** Every 1.x server serves at least two protocol versions
  (`MIN_PROTOCOL_VERSION` <= `PROTOCOL_VERSION` - 1), not only "the immediately
  previous window unless retirement is explicit" as before 1.0.
- **Upgrades.** An upgrade accepts databases from every release of the 3
  previous minor lines and every 1.x release; each is listed in
  `docs/SUPPORT_POLICY.md` with a fixture in `tests/fixtures/storage/`, and
  `scripts/verify_support_policy.py` fails when one is missing.
- **Deprecation notice.** A syscall variant, CLI flag or config key is removed
  only after a deprecation notice of 2 minor releases and 6 months, announced
  under `### Deprecated` in `CHANGELOG.md`.

## Repository merge policy

`main` must require pull requests, at least one approving review, conversation
resolution, and the `Required release gates` status. Force-pushes and branch
deletion are blocked. Repository administrators retain an emergency bypass;
using it for an ordinary merge violates release policy and must be documented
as an incident. Secret-backed provider qualification is not part of
deterministic PR CI. The manual `Live provider qualification` workflow runs one
governed OpenAI turn using the protected `provider-qualification` environment;
the broader provider/tool/streaming matrix remains tracked separately.

## Toward a stable API (the 1.0 bar)

`1.0.0` is gated on a **versioned, stable wire protocol**. The negotiation
mechanism shipped in v0.3.0 with protocol version 1. The current unreleased tree
adds version 2 while continuing to serve versions 1 through 2:

- The protocol carries an explicit version, `kernel::syscall_server::PROTOCOL_VERSION`
  (currently **2** in the unreleased tree, serving **1..=2**), versioned
  independently of the crate release. Bump it on any
  wire-breaking change (a removed/renamed variant or field); additive changes (a
  new optional syscall) don't.
- A client negotiates with the optional `Syscall::Hello { protocol_version }`
  handshake and learns the server's `[MIN_PROTOCOL_VERSION, PROTOCOL_VERSION]`
  window plus fine-grained feature identifiers. An out-of-range client — or one talking to a server too old to
  understand `Hello` — gets a clear `SdkError::IncompatibleProtocol` up front
  rather than a confusing failure on a later syscall.
- The SDK pins the version it was built against (re-exported `PROTOCOL_VERSION`)
  and negotiates automatically on connect; `KernelClient::hello()` remains
  available for explicit inspection.
- `Syscall::DescribeProtocol` publishes draft-2020-12 request/reply/MCP schemas,
  compatibility behavior, and framing/deadline/connection bounds before auth.
- Golden fixtures under `protocol/` retain the released v1 shape and current v2
  contract; exhaustive authorization tests also prove all request operations
  appear exactly once in the published schema.

Version 1 keeps the released prose-only error reply. Version 2 adds stable typed
error categories and a retry hint; a connection that omits `Hello` stays on v1.
The compatibility/deprecation, ordered streaming, request-id cancellation,
backpressure, and provider-granularity rules are documented in
`docs/PROTOCOL.md`. Until 1.0, any wire-breaking minor must bump
`PROTOCOL_VERSION`, retain the immediately previous window and fixtures unless
retirement is explicit, and call out the migration in the changelog.

Every supported request operation must also remain represented in
`protocol/v1/requests.json` or `protocol/v2/requests.json` as applicable.
Regenerate those files with the `export-wire-fixtures` example and run
`python3 scripts/verify_wire_fixtures.py`; the Rust and Python regression suites
both reject schema, type, version, or operation-set drift.

Connection lifecycle changes must preserve the documented application ping,
idle-close, and client-half-close/peer-EOF contract for raw, SDK, TLS, Unix, and
MCP callers. Keep the recommended keepalive and graceful-close deadlines in
`DescribeProtocol`, exercise short idle windows in regression tests, and do not
introduce a private MCP shutdown RPC.

Framing changes must use the incremental decoder in `wire_io`, keep its
retained and allocated capacity at or below the advertised frame limit, pass
the deterministic ordered/fragmented/shuffled property suite, and leave both
`wire_syscall` and `wire_transport` fuzz targets buildable. The protected
extended-security workflow runs each target and preserves its corpus and crash
artifacts.
