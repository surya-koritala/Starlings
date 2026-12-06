# Licensing

Starlings is licensed under the Apache License 2.0 ([LICENSE](../LICENSE),
[NOTICE](../NOTICE)). Releases up to and including v0.3.0 were published as AI
Agent OS under AGPL-3.0-only and remain available under that license; the
AGPL's network-service source offer (section 13) applies to those releases, not
to the Apache-2.0 code.

Contributions are accepted under Apache-2.0 (inbound = outbound, section 5); see
[CONTRIBUTING.md](../CONTRIBUTING.md#license-of-contributions).

## What every release artifact carries

Every CLI archive, desktop bundle and container image produced by
`.github/workflows/release.yml` contains `LICENSE`, `NOTICE` and
`THIRD-PARTY-LICENSES.txt`. The last is generated per artifact by
`scripts/build_third_party_licenses.py` from `cargo metadata` for the artifact's
target (and, for the desktop app, the installed npm tree): every third-party
package with its version, declared license, source URL, the copyright lines
found in its license files, and the full text of every license and NOTICE file
it ships. `scripts/verify_release_assets.py` fails the release if a CLI archive
lacks any of the three files; the release workflow checks the desktop bundles
on Linux and macOS and the container images directly. The CycloneDX and SPDX
SBOMs are supply-chain evidence, not a license manifest.

## Obligations by license family

The licenses below are the ones `deny.toml` allows; `cargo deny check licenses`
rejects anything else.

| License | Obligation for binary distribution | How it is met |
| --- | --- | --- |
| Apache-2.0 | Give recipients a copy of the license; keep copyright and attribution notices; pass on the contents of any NOTICE file | License text and every NOTICE file of each package are reproduced in `THIRD-PARTY-LICENSES.txt`; our own notices in `NOTICE` |
| Apache-2.0 WITH LLVM-exception | As Apache-2.0, except that the exception waives the notice requirements for code embedded in compiled object form | Treated as Apache-2.0: the texts are reproduced anyway |
| BSD-2-Clause | Reproduce the copyright notice, conditions and disclaimer in the documentation | Copyright lines and license text in `THIRD-PARTY-LICENSES.txt` |
| BSD-3-Clause | As BSD-2-Clause; no endorsement using contributors' names | As BSD-2-Clause; the project does not use their names |
| BSL-1.0 | Keep the notice in source copies; none for machine-executable object code | Text reproduced anyway |
| CC0-1.0 | None (public-domain dedication) | Listed for completeness |
| CDLA-Permissive-2.0 | Provide the agreement text with shared data | Text reproduced in `THIRD-PARTY-LICENSES.txt` |
| ISC | Keep the copyright and permission notice | Copyright lines and license text in `THIRD-PARTY-LICENSES.txt` |
| MIT | Keep the copyright and permission notice in all copies or substantial portions | Copyright lines and license text in `THIRD-PARTY-LICENSES.txt` |
| MPL-2.0 | Make the source of covered files available and tell recipients how to get it; keep the license | Covered files are unmodified crates from crates.io or npm; each entry names its source URL, and the license text is reproduced |
| Unicode-3.0 | Include the copyright and permission notice with the data files or software | Notice and text reproduced in `THIRD-PARTY-LICENSES.txt` |
| Unlicense | None (public-domain dedication) | Listed for completeness |
| Zlib | Do not misrepresent the origin; keep the notice in source distributions | Text reproduced anyway |

`deny.toml` also allows two licenses for the `sqlcipher-src` crate only: the
SQLite blessing (a public-domain dedication; no obligation) and WTFPL (no
obligation). Both texts are reproduced with that crate's entry.

Where a package ships no copyright line, its entry says so and names the
authors from its manifest. A package that declares no license fails the
generator.
