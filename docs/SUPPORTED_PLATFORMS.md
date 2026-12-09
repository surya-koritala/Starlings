# Supported platforms and installation evidence

Starlings installs as a user-space runtime on an existing host OS. Architecture
support does not qualify every machine, GPU, model, peripheral, or sandbox backend.
Remote providers require network access; on-device models have separate memory and
model qualification requirements.

## Published artifacts

Releases `v0.1.0` to `v0.3.0` carry **no binary assets**.
`scripts/backfill_release_evidence.sh --upload` attaches to each a backfilled
`RELEASE-EVIDENCE.md` stating what was and was not proven at the time.
Every stable `vX.Y.Z` tag cut after 2026-12-06 publishes the rows below through
`release.yml`, together with `SHA256SUMS`, a `.sigstore.json` bundle per asset,
GitHub build provenance, the SBOMs, `RELEASE-EVIDENCE.md` and the installers
`install.sh` and `install.ps1`. A preview tag `vX.Y.Z-preview.N` publishes the same
rows through the same gates as a GitHub prerelease labelled preview, without
desktop installers ([RELEASING.md](../RELEASING.md#preview-builds)). The installers
and channels are described in [INSTALL.md](INSTALL.md). The restricted
`v0.4.0-rc.1` Linux profile is separate: see [the Linux CLI RC guide](LINUX_CLI_RC.md).

"Published" means built natively, byte-for-byte reproducible (CLI), tested in
release CI, and attached to the GitHub release. It does **not** mean the
downloaded asset has been qualified on a clean host: no published row is
qualified from its final downloadable artifact yet. The OS floors are build
floors, not tested promises for older host versions.

| Kind | Target | OS floor | Architecture | Formats | Support tier | Runtime dependencies |
| --- | --- | --- | --- | --- | --- | --- |
| CLI | `x86_64-unknown-linux-gnu` | Ubuntu 22.04; glibc 2.35+ | x86_64 | .zip | Published; built and tested in release CI | glibc; no GTK or WebKitGTK |
| CLI | `aarch64-unknown-linux-gnu` | Ubuntu 22.04; glibc 2.35+ | aarch64 (arm64) | .zip | Published; built and tested in release CI; fresh-host install of a CI archive passes | glibc; no GTK or WebKitGTK |
| CLI | `x86_64-apple-darwin` | macOS 13.0+ | x86_64 (Intel) | .zip | Published; built and tested in release CI; not notarized | macOS system libraries |
| CLI | `aarch64-apple-darwin` | macOS 13.0+ | aarch64 (Apple Silicon) | .zip | Published; built and tested in release CI; fresh-host install of a CI archive passes; not notarized | macOS system libraries; native arm64, no Rosetta |
| CLI | `x86_64-pc-windows-msvc` | Windows 11 build 22000+ | x86_64 | .zip | Published; built and tested in release CI; not Authenticode-signed | Windows system libraries |
| Container | `linux/amd64` | Docker Engine 20.10+ or another OCI runtime | x86_64 | OCI image | Published; boot, non-root and restart persistence checked in release CI | none outside the image |

Each CLI archive `starlings-vX.Y.Z-TARGET.zip` contains `starlings`,
`starlings-server`, `starlings-tui`, `starlingsctl` and `starlings-code` (`.exe`
on Windows), plus `LICENSE`, `NOTICE` and `THIRD-PARTY-LICENSES.txt`. Its SBOM is
`starlings-vX.Y.Z-TARGET.cdx.json`. The container images are
`ghcr.io/surya-koritala/starlings:X.Y.Z` and `:X.Y.Z-sandbox`; the release notes
pin both by digest, their SPDX SBOMs are `starlings-vX.Y.Z-container.spdx.json`
and `starlings-vX.Y.Z-container-sandbox.spdx.json`, and the license files are in
`/usr/share/doc/starlings/`.

Optional archives, built by the release workflow's `release-extra-artifacts` job
and attached when their build succeeds (a release without them is still complete):
`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` (statically linked, for
Alpine and for glibc older than 2.35; on 2026-12-09 the x86_64 build was built in Alpine,
and installed by `install.sh` and run in a clean Alpine 3 container), and `aarch64-linux-android` and `x86_64-linux-android` (API level 24, for
Termux; not yet run on a device). `install.sh` picks them up and builds from source
where a release lacks them. Windows ARM64, 32-bit hosts, iOS, bare-metal boot images and
`linux/arm64` container images are not published. Linux archives are built on
Ubuntu 22.04 on their native CPU, so the build does not raise the glibc floor;
macOS archives select the 13.0 deployment floor.

## Desktop installers (built, not published)

`release.yml` builds these installers only when desktop assets are switched on
(the `desktop_assets` input of a manual run, or the `DESKTOP_ASSETS_QUALIFIED`
repository variable for a tag), and a tag publishes them only after
`scripts/verify_desktop_publication.py` finds evidence for all four preconditions
in [desktop distribution](DESKTOP_DISTRIBUTION.md#fail-closed-publication). No
release carries them yet.

| Kind | Target | OS floor | Architecture | Formats | Support tier | Runtime dependencies |
| --- | --- | --- | --- | --- | --- | --- |
| Desktop | `x86_64-unknown-linux-gnu` | Ubuntu 22.04; glibc 2.35+ | x86_64 | .deb, .AppImage | Not published; CI candidate; release GPG key and clean-host qualification pending | GTK 3 (`libgtk-3-0`), WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`); Secret Service for credentials; FUSE 2 for normal AppImage launch |
| Desktop | `aarch64-unknown-linux-gnu` | Ubuntu 22.04; glibc 2.35+ | aarch64 (arm64) | .deb, .AppImage | Not published; CI candidate; release GPG key and clean-host qualification pending | GTK 3 (`libgtk-3-0`), WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`); Secret Service for credentials; FUSE 2 for normal AppImage launch |
| Desktop | `x86_64-apple-darwin` | macOS 13.0+ | x86_64 (Intel) | .dmg, .app.tar.gz | Not published; CI candidate; Developer ID, notarization, and clean-host qualification pending | system WKWebView and Keychain |
| Desktop | `aarch64-apple-darwin` | macOS 13.0+ | aarch64 (Apple Silicon) | .dmg, .app.tar.gz | Not published; CI candidate; Developer ID, notarization, and clean-host qualification pending | system WKWebView and Keychain; native arm64, no Rosetta |
| Desktop | `x86_64-pc-windows-msvc` | Windows 11 build 22000+ | x86_64 | .msi, -setup.exe, .msix | Not published; CI candidate; Authenticode and clean-host qualification pending | WebView2 Evergreen runtime; Windows Credential Manager |

Desktop names bind OS and architecture: `starlings-vX.Y.Z-desktop-PLATFORM` plus
`.deb`/`.AppImage` (Linux), `.dmg`/`.app.tar.gz` (macOS) or `.msi`/`-setup.exe`/`.msix`
(Windows), each with a `starlings-vX.Y.Z-desktop-PLATFORM.cdx.json` SBOM. Every
format except DMG and MSIX also has the Tauri updater `.sig`, which is distinct from
native platform signing. `LICENSE`, `NOTICE` and `THIRD-PARTY-LICENSES.txt` are in
the app's resource directory.

`scripts/verify_supported_platforms.py` rejects missing or extra rows in either
table, a published row for a matrix that is not published, duplicate targets,
architecture/runner mismatches, format drift, macOS floor drift, and any asset
name in the commands below that the release workflow does not produce. Its
negative regressions run in CI with the Python contract suite.

## Verify a published release

Install `gh`, `cosign` and SHA-256 tools, then download the exact tag:

```bash
export STARLINGS_TAG=vX.Y.Z
mkdir "starlings-${STARLINGS_TAG}"
cd "starlings-${STARLINGS_TAG}"
gh release download "$STARLINGS_TAG" --repo surya-koritala/Starlings
sha256sum --check SHA256SUMS
# macOS without GNU coreutils: shasum -a 256 --check SHA256SUMS
```

Verify the archive for your platform, for example Linux x86_64, then check its
license files:

```bash
asset="starlings-${STARLINGS_TAG}-x86_64-unknown-linux-gnu.zip"
identity="https://github.com/surya-koritala/Starlings/.github/workflows/release.yml@refs/tags/${STARLINGS_TAG}"
for candidate in "$asset" SHA256SUMS; do
  cosign verify-blob --bundle "${candidate}.sigstore.json" \
    --certificate-identity "$identity" \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com \
    "$candidate"
  gh attestation verify "$candidate" --repo surya-koritala/Starlings \
    --signer-workflow surya-koritala/Starlings/.github/workflows/release.yml \
    --source-ref "refs/tags/${STARLINGS_TAG}" --deny-self-hosted-runners
done
unzip -l "$asset" | grep -E 'LICENSE|NOTICE|THIRD-PARTY-LICENSES.txt'
```

The other archives are `starlings-${STARLINGS_TAG}-aarch64-unknown-linux-gnu.zip`,
`starlings-${STARLINGS_TAG}-x86_64-apple-darwin.zip`,
`starlings-${STARLINGS_TAG}-aarch64-apple-darwin.zip` and
`starlings-${STARLINGS_TAG}-x86_64-pc-windows-msvc.zip`. CLI archives carry no
native signature (no Developer ID, Authenticode or GPG): Sigstore, the checksum
manifest and provenance are their only signatures. macOS may quarantine the
extracted binaries; clear it only after the checks above pass.

On Windows, check the manifest and an archive in PowerShell:

```powershell
$StarlingsTag = 'vX.Y.Z'
gh release download $StarlingsTag --repo surya-koritala/Starlings
Get-Content SHA256SUMS | ForEach-Object {
  if ($_ -notmatch '^([0-9a-f]{64})\s+\*?(?:\./)?([^/\\]+)$') { throw 'Invalid checksum row' }
  if ((Get-FileHash -Algorithm SHA256 -LiteralPath $Matches[2]).Hash.ToLowerInvariant() -ne $Matches[1]) { throw 'Checksum mismatch' }
}
$Asset = "starlings-$StarlingsTag-x86_64-pc-windows-msvc.zip"
$Identity = "https://github.com/surya-koritala/Starlings/.github/workflows/release.yml@refs/tags/$StarlingsTag"
cosign verify-blob --bundle "$Asset.sigstore.json" --certificate-identity $Identity --certificate-oidc-issuer https://token.actions.githubusercontent.com $Asset
if ($LASTEXITCODE -ne 0) { throw 'Sigstore verification failed' }
gh attestation verify $Asset --repo surya-koritala/Starlings --signer-workflow surya-koritala/Starlings/.github/workflows/release.yml --source-ref "refs/tags/$StarlingsTag" --deny-self-hosted-runners
if ($LASTEXITCODE -ne 0) { throw 'GitHub provenance verification failed' }
```

Verify a container image by the digest in the release notes:

```bash
image="ghcr.io/surya-koritala/starlings@sha256:<digest from the release notes>"
gh attestation verify "oci://${image}" --repo surya-koritala/Starlings \
  --signer-workflow surya-koritala/Starlings/.github/workflows/release.yml \
  --source-ref "refs/tags/${STARLINGS_TAG}"
cosign verify-attestation --type spdxjson "$image" \
  --certificate-identity "https://github.com/surya-koritala/Starlings/.github/workflows/release.yml@refs/tags/${STARLINGS_TAG}" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com > /dev/null
```

### Native signatures for desktop installers

Once desktop installers are published, each must also pass its native check
before installation. A missing or failing native signature is a stop condition
even when Sigstore and the checksums pass.

```bash
# macOS, after opening the matching DMG and copying Starlings.app:
codesign --verify --deep --strict --verbose=2 '/Applications/Starlings.app'
spctl --assess --type execute --verbose=2 '/Applications/Starlings.app'
xcrun stapler validate '/Applications/Starlings.app'
test "$(lipo -archs '/Applications/Starlings.app/Contents/MacOS/tauri-app')" = arm64
```

```powershell
$Installer = "starlings-$StarlingsTag-desktop-windows-x86_64-setup.exe"
if ((Get-AuthenticodeSignature -LiteralPath $Installer).Status -ne 'Valid') { throw 'Native Authenticode verification failed' }
signtool verify /pa $Installer
```

### Linux release signing key

Linux `.deb` and `.AppImage` assets get a detached ASCII-armored signature,
`<asset>.asc`, made by the release GPG key. There is no apt repository: the
signatures cover release assets only.

Release signing key fingerprint: `82BD 0600 966F 0CDD 0ACB 434A 9E71 EEA4 269D E7FD`

When the key exists, its public half is checked in as
`packaging/starlings-release-signing-key.asc`, published with every release as
`starlings-release-signing-key.asc`, and its fingerprint replaces the line above
in the form ``Release signing key fingerprint: `XXXX XXXX ...` ``. Verify:

```bash
asset="starlings-${STARLINGS_TAG}-desktop-linux-x86_64.deb"
gpg --show-keys starlings-release-signing-key.asc   # fingerprint must equal the one above
gpg --import starlings-release-signing-key.asc
gpg --verify "${asset}.asc" "$asset"
```

Custody (maintainer decisions, recorded in [desktop
distribution](DESKTOP_DISTRIBUTION.md#linux-release-signing-key)): the private
key and passphrase are secrets of the protected `release-signing` GitHub
environment; the release workflow signs on a runner that holds them and verifies
on a separate runner that imports only the published public key, rejecting a
tampered copy of every package.

## CI installation evidence

The native ARM workflow builds each CLI binary twice, compares every byte, checks
the Mach-O/ELF architecture, and archives a deterministic ZIP and CycloneDX SBOM.
A distinct fresh runner downloads those artifacts, checks their SHA-256 files,
extracts the final archive without Cargo, executes all five version entry points,
boots the installed server, rejects unauthenticated access, creates multiple
agents, and proves private storage survives server restart without leaking between
agents. Reports bind source SHA, archive digest, actual OS/CPU, and results.
This is keyless CI install evidence for a CI archive, not native signing or a
qualification of the published release asset. Paid providers and local models are
not invoked.
