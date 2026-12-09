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
| macOS Intel and Apple Silicon | Native app bundle and DMG; macOS 13.0 candidate floor | CI candidate; Developer ID signing, notarization and stapling wired, certificate not provisioned; clean-host qualification pending |
| Windows x86-64 | MSI, NSIS installer and MSIX | CI candidate; Authenticode signing wired, certificate not provisioned; clean-host qualification pending |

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
are the same on every channel and for an operator-set `endpoint`.

The release workflow writes the update feed as one directory per channel,
`scripts/build_desktop_update_feed.py` output, uploaded by `assemble` as the
`desktop-update-feed` workflow artifact:

| Feed file | Written by | Served at (app default) |
| --- | --- | --- |
| `stable/latest.json` | every stable tag with desktop installers | `releases/latest/download/latest.json`: the same bytes are the stable release's `latest.json` asset (`assemble` checks with `cmp`) |
| `preview/latest.json` | every stable tag, and a preview tag with desktop installers | `releases/download/preview/latest.json`: the `latest.json` asset of a release tagged `preview` |

A stable release is the newest build on both channels, so it writes both files.
Each file is the strict manifest described above (signed updater artifacts and
the version's `CHANGELOG.md` section as release notes); a missing or malformed
`.sig` refuses the whole feed. The workflow publishes nothing to a moving
address: the stable address follows GitHub's latest release by itself, and the
preview address answers only after a maintainer uploads the feed's
`preview/latest.json` to the `preview` release (see
[Cutting a release](#cutting-a-stable-or-preview-release)). Until then the
preview channel falls back to the stable manifest. Preview tags build no
desktop installers today, so the preview feed carries stable versions only. To
serve the feed from another HTTPS host, copy the directory there unchanged and
set `[updates] endpoint` to `https://HOST/<channel>/latest.json`.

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

## Native signing

Signing reads only GitHub Actions secrets of the protected `release-signing`
environment, which the `desktop-artifacts` and `linux-signatures` jobs use;
nothing is stored in the repository. A build is **meant to be signed** when it
runs for a `v*` tag, or for a manual run with the `native_signing` input set
(`desktop-release-contract` outputs `sign=true`). Such a build fails at
`scripts/require_native_signing.py` when a secret for its OS is missing, and
`linux-signatures` fails without the GPG key: it never ships unsigned. A manual
run without `native_signing` builds unsigned qualification installers and says
so; a partial set of credentials fails every run. Pull-request CI (`ci.yml`)
does not build installers and reads none of these secrets.

### What to provide

| Secret (environment `release-signing`) | What it is | Used by |
| --- | --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | the minisign key pair whose public half is in `tauri.conf.json` (`cargo tauri signer generate`); required for every desktop build | updater `.sig` files and the update feed |
| `APPLE_CERTIFICATE` | base64 of a `.p12` export of a **Developer ID Application** certificate and its private key (Apple Developer Program membership) | macOS jobs |
| `APPLE_CERTIFICATE_PASSWORD` | the `.p12` export password | macOS jobs |
| `APPLE_SIGNING_IDENTITY` | the certificate's full name, `Developer ID Application: NAME (TEAMID)` | `codesign`, Tauri |
| `APPLE_TEAM_ID` | the ten-character Apple team ID | notarization, signature check |
| `APPLE_ID`, `APPLE_PASSWORD` | an Apple ID in the team and an app-specific password for it | `notarytool`, Tauri notarization |
| or `APPLE_API_ISSUER`, `APPLE_API_KEY`, `APPLE_API_PRIVATE_KEY` | an App Store Connect API key (Developer role): issuer ID, key ID and the `.p8` file contents; used instead of the Apple ID pair when set | `notarytool`, Tauri notarization |
| `WINDOWS_CERTIFICATE` | base64 of a `.pfx` code-signing certificate with its private key (OV or EV from a public CA; an EV key on a hardware token cannot be exported this way) | Windows job |
| `WINDOWS_CERTIFICATE_PASSWORD` | the `.pfx` password | Windows job |
| `STARLINGS_RELEASE_GPG_PRIVATE_KEY`, `STARLINGS_RELEASE_GPG_PASSPHRASE` | the Linux release key (see below) | `linux-signatures` |

Repository variables: `DESKTOP_ASSETS_QUALIFIED` (`true` lets tags build desktop
installers), and the publication-evidence identities
`STARLINGS_RELEASE_GPG_FINGERPRINT`, `STARLINGS_MACOS_SIGNING_IDENTITY` and
`STARLINGS_WINDOWS_SIGNING_IDENTITY` read by `verify_desktop_publication.py`.
Azure Trusted Signing is not wired; it would replace the two `WINDOWS_*`
secrets with a Tauri `signCommand`.

### What each job does

- `desktop-release-contract`: version and asset checks, the tag shape, whether
  the run builds installers (`desktop`) and must sign them (`sign`), and for a
  tag the publication evidence below.
- `desktop-artifacts` (one runner per platform): checks the updater key and the
  native credentials, then
  - **macOS**: imports the Developer ID certificate into a temporary keychain;
    `cargo tauri build` signs the app with the hardened runtime, notarizes and
    staples it; the DMG is then signed, notarized with `notarytool` and
    stapled, and `codesign --verify`, `spctl` and `stapler validate` must
    accept the app and the DMG, with the expected team ID.
  - **Windows**: imports the `.pfx` into the user certificate store and passes
    its thumbprint to Tauri, which signs the executable, MSI and NSIS installer
    (SHA-256, RFC 3161 timestamp); every installer must report a valid,
    timestamped signature from that certificate. `scripts/build_msix.py` then
    packs the same executable, the license files and
    `packaging/msix/Assets` with a manifest rendered from
    `packaging/msix/AppxManifest.xml` (Publisher = the certificate subject;
    version `X.Y.Z.0`) using MakeAppx, signs it with signtool and verifies it.
  - **Linux**: builds the `.deb` and AppImage; GPG signatures come from
    `linux-signatures`.
  - every platform: collects the installers and updater `.sig` files under
    architecture-bound names and writes an SBOM.
- `linux-signatures`: detached GPG signatures for the Linux packages.
- `assemble`: verifies the GPG signatures, writes `latest.json` and the
  per-channel feed, checksums, Sigstore bundles and provenance.
- `publish`: a draft GitHub release, made public once every asset is listed.

The MSIX installs as a full-trust desktop app on Windows 11 and uses the
installed WebView2 runtime. It is not updated by the in-app updater; MSIX users
update by installing a newer MSIX.

## Cutting a stable or preview release

1. Prepare the version and `CHANGELOG.md` section as in
   [RELEASING.md](../RELEASING.md); `python3 scripts/verify_desktop_release.py --tag vX.Y.Z`.
2. Optionally rehearse: run `release.yml` manually with `desktop_assets` and
   `native_signing` set; the `qualification-N` bundle then holds signed,
   notarized installers but nothing is published.
3. **Stable**: push the tag `vX.Y.Z`. With `DESKTOP_ASSETS_QUALIFIED=true` and
   the publication evidence present, the release carries the signed
   installers, `latest.json`, and the `desktop-update-feed` artifact with
   `stable/latest.json` and `preview/latest.json`. Installed apps on the
   stable channel see it at once through `releases/latest/download/latest.json`.
   To move the preview channel to it, upload the feed's preview file:
   `gh release upload preview desktop-update-feed/preview/latest.json --clobber`
   (create the `preview` release once with `gh release create preview --prerelease --latest=false`).
4. **Preview**: push `vX.Y.Z-preview.N`. It publishes the CLI and container
   assets as a prerelease and, by the preview rules, no desktop installers or
   feed.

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
`release.yml` builds updater-signed installers only when its `desktop_assets`
input is set (natively signed only when `native_signing` is also set); a `v*`
tag builds them only when the repository variable `DESKTOP_ASSETS_QUALIFIED` is
`true`, and always natively signed. Without them the tag still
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
publication do not run. The macOS and Windows signing steps exist (see
[Native signing](#native-signing)), but the lifecycle workflow does not yet, so
no tag can publish desktop installers today. Skipping
or weakening that gate is not a release procedure. The remaining work is tracked
by issue #126.
