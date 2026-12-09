# Desktop distribution

The desktop client has a reproducible release and signed-updater foundation,
but it is not yet a publicly supported installer. The release workflow produces
**qualification artifacts only**, builds them only when desktop assets are
switched on, and fails closed unless the protected Tauri updater signing
identity is available. Stable tags publish the CLI archives, container images
and supply-chain assets without them (see [Fail-closed publication](#fail-closed-publication)).

| Platform | Qualification bundles | Support tier |
| --- | --- | --- |
| Linux x86-64 and arm64 | Debian package and AppImage, built natively on Ubuntu 22.04 | CI candidate; GPG signing wired, release key not provisioned; clean-host qualification pending |
| macOS Intel and Apple Silicon | Native app bundle and DMG; macOS 13.0 candidate floor | CI candidate; Developer ID, notarization, stapling, and clean-host qualification pending |
| Windows x86-64 | MSI and NSIS installer | CI candidate; Authenticode and clean-host qualification pending |

The [platform matrix](SUPPORTED_PLATFORMS.md) distinguishes published assets from
candidate CI artifacts and lists exact names, OS floors, dependencies, and
per-platform verification. No desktop installer is currently published.

Every bundle is built from the production frontend, receives a CycloneDX SBOM,
is included in the release SHA-256 manifest, and is covered by the workflow's
keyless Sigstore signature and GitHub build provenance. Those supply-chain
proofs do not replace native platform signing.

## Signed updater contract

The desktop embeds a Tauri minisign public key and checks one HTTPS endpoint:
`https://github.com/surya-koritala/starlings/releases/latest/download/latest.json`.
The private key and its password are never stored in the repository. Release
jobs require `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` from protected GitHub Actions secrets;
missing values stop the build before packaging.

Tauri creates updater artifacts and `.sig` files for the Debian, AppImage,
macOS app, MSI, and NSIS formats. `scripts/build_desktop_update_manifest.py`
then creates a strict static manifest for tagged builds. It requires exactly one
artifact/signature pair for every supported architecture and installer type, embeds signature
contents rather than paths, binds download URLs to the exact `vX.Y.Z` tag, and
rejects malformed signatures, ambiguous assets, non-SemVer versions, and tag
drift. A real Tauri-signed fixture proves the checked-in public key accepts the
expected bytes and rejects tampering.

The collector binds every filename to the native OS/architecture before artifacts
are combined, including the otherwise colliding macOS app archives. The manifest
rejects missing architectures, unlabelled assets, and duplicate matches rather
than selecting the first file with a matching suffix.

The Settings screen checks update metadata without exposing the updater plugin
directly, bounds all data crossing IPC, and requires a second confirmation
naming the exact version. Installation rechecks that version, prevents
concurrent installs, downloads only over the configured HTTPS endpoint, and
lets Tauri verify the mandatory signature before native installation. A version
change between review and installation is rejected.

This is not rollback qualification. Operators must retain the prior signed
installer; automatic downgrade is not enabled. Clean-host install, upgrade,
failed-update, and operator-led rollback evidence remains required for every
supported platform.

### Update channels

The app's `[updates] channel` (see [DESKTOP_APP.md](DESKTOP_APP.md)) chooses
which manifest addresses are read: the stable channel uses only the endpoint
in `tauri.conf.json`; the preview channel first tries
`releases/download/preview/latest.json` and then that endpoint. The public
key, the signature check and the reviewed-version check before installation
are the same on every channel and for an operator-set `endpoint`. Preview
builds publish no desktop installers and no `latest.json`, so the preview
address answers nothing until a release workflow publishes one.

## Version and asset contract

`scripts/verify_desktop_release.py` blocks drift between every workspace crate,
the Tauri configuration, the UI package and lockfile, and an optional `vX.Y.Z`
release tag. It also validates the checked-in multi-resolution PNG, ICO, and
ICNS assets generated from `crates/tauri-app/icons/app-icon.svg`.

Run it before packaging:

```bash
python3 scripts/verify_desktop_release.py
python3 scripts/verify_desktop_release.py --tag v0.3.0
```

The source SVG is the editable asset. Regenerate platform files with the pinned
Tauri CLI version used by `.github/workflows/release.yml`; do not hand-edit the
generated binaries.

## Linux release signing key

Linux `.deb` and `.AppImage` assets are signed with detached, ASCII-armored GPG
signatures (`<asset>.asc`). An apt repository is out of scope: it is a separate
key-management and hosting commitment, and nothing here publishes one.

- **Storage.** The private key (`STARLINGS_RELEASE_GPG_PRIVATE_KEY`, armored)
  and its passphrase (`STARLINGS_RELEASE_GPG_PASSPHRASE`) are secrets of the
  protected `release-signing` GitHub environment, used only by the
  `linux-signatures` job. The public key is checked in as
  `packaging/starlings-release-signing-key.asc`, its fingerprint is the
  repository variable `STARLINGS_RELEASE_GPG_FINGERPRINT` and is printed in
  [SUPPORTED_PLATFORMS.md](SUPPORTED_PLATFORMS.md#linux-release-signing-key).
- **Signing.** `scripts/linux_package_signatures.py sign` imports the key into a
  throwaway keyring, refuses to sign unless it is the checked-in public key, and
  signs every package. Without the secret the job prints a notice and the
  packages stay unsigned.
- **Verification.** The `assemble` job, on a runner that never sees the private
  key, imports only the checked-in public key, requires its fingerprint to equal
  the documented one, verifies every `.asc`, and checks that a tampered copy of
  each package fails. A stable tag that publishes desktop packages without
  signatures fails.
- **Rotation (maintainer decision, pending).** Proposed: an offline certify-only
  primary key with a signing subkey that expires after two years; a new key is
  announced in the release notes of the last release signed by the old one and
  replaces the checked-in public key, variable and documented fingerprint in one
  change.
- **Revocation certificate custody (maintainer decision, pending).** Proposed: the
  certificate generated with the key is held offline by the maintainers named
  in [GOVERNANCE.md](../GOVERNANCE.md), never in GitHub.

No key has been created yet, so no release carries Linux signatures.

## Fail-closed publication

Desktop installers are an optional part of a release. A manual dispatch of
`release.yml` builds updater-signed but native-unsigned installers only when its
`desktop_assets` input is set; a `v*` tag builds them only when the repository
variable `DESKTOP_ASSETS_QUALIFIED` is `true`. Without them the tag still
publishes the CLI archives, container images, SBOMs, `SHA256SUMS`, Sigstore
bundles, provenance and `RELEASE-EVIDENCE.md`, and the release notes name the
omitted desktop assets.

When a tag does include desktop installers, `desktop-release-contract` runs
`scripts/verify_desktop_publication.py`, which fails closed unless it finds
evidence for each of these preconditions against the exact tagged commit:

1. protected native signing identities for Linux, macOS, and Windows
   (`STARLINGS_RELEASE_GPG_FINGERPRINT`, `STARLINGS_MACOS_SIGNING_IDENTITY`,
   `STARLINGS_WINDOWS_SIGNING_IDENTITY`), and a verified native signature on
   every tested installer;
2. macOS notarization and stapling;
3. clean-host install, upgrade, failed-update, and rollback tests on every
   desktop platform, in `desktop-lifecycle.json` from a successful run of
   `desktop-lifecycle-qualification.yml` for the same commit, whose Sigstore
   bundle verifies against that workflow;
4. an explicit supported OS/architecture matrix and user-facing verification
   instructions that match the release matrices
   (`scripts/verify_supported_platforms.py`), covered by the report.

Missing evidence is a failure, never a pass, and the desktop jobs, `assemble` and
publication do not run. The lifecycle workflow and the macOS and Windows signing
steps do not exist yet, so no tag can publish desktop installers today. Skipping
or weakening that gate is not a release procedure. The remaining work is tracked
by issue #126.
