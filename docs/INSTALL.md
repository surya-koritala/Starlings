# Install, update and uninstall

Starlings installs as five command-line programs: `starlings` (the agent),
`starlings-server`, `starlingsctl`, `starlings-tui` and `starlings-code`. Pick one
way to install it.

| Way | Platforms | Updates with |
|---|---|---|
| [One-line installer](#one-line-installer) | Linux (glibc 2.35+), macOS 13+, Windows 11 | `starlings update` |
| [Container image](#container-image) | any Docker or OCI runtime on x86_64 | `docker pull` |
| [Nix flake](#nix) | Linux, macOS (built on x86_64 Linux) | `nix profile upgrade` |
| [From source](#from-source) | anywhere Rust 1.97 builds | `cargo install` again |

## One-line installer

Linux and macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1 | iex
```

Then open a new terminal and run `starlings --help`; [QUICKSTART.md](QUICKSTART.md)
points it at a model.

The installer needs no administrator rights. It:

1. detects the operating system and CPU (x86_64 or arm64; an x86_64 shell under
   Rosetta gets the native Apple Silicon build). Android in Termux gets the
   `*-linux-android` archive, and musl Linux such as Alpine or glibc older than 2.35
   the static `*-unknown-linux-musl` archive. When a release lacks that archive
   (they are optional, see [SUPPORTED_PLATFORMS.md](SUPPORTED_PLATFORMS.md)) it
   builds that release tag with `cargo install` instead, installing the build tools
   with `pkg` in Termux and naming the `apk` packages on Alpine, and records the
   result so `starlings update` and `starlings uninstall` work on it. It stops with a reason on macOS older than 13 and 32-bit systems
   (Windows on ARM64 gets the x64 build under emulation, with a warning that this
   is not tested);
2. finds the newest release on the chosen [channel](#channels);
3. downloads `starlings-<tag>-<target>.zip` and `SHA256SUMS` from the GitHub release;
4. **refuses to install unless the archive's SHA-256 is the one listed**;
5. verifies the release's Sigstore signature of `SHA256SUMS` when
   [`cosign`](https://docs.sigstore.dev/cosign/system_config/installation/) is
   installed, and the archive's GitHub build provenance when
   [`gh`](https://cli.github.com) is installed and signed in, and says plainly
   when it could check only the checksum;
6. checks that the archive holds exactly the expected files and that its
   `starlings --version` reports the release, then copies the programs into
   `~/.local/bin` (`%LOCALAPPDATA%\Programs\Starlings\bin` on Windows) and the
   license files into `share/doc/starlings` beside it;
7. puts that directory on your PATH: on Linux and macOS it adds a marked block to
   your shell's startup file (`~/.zshrc`; `~/.bashrc` and `~/.profile` or
   `~/.bash_profile`; fish's `conf.d/starlings.fish`; otherwise `~/.profile`)
   unless the directory is already on PATH; on Windows it adds it to your user
   PATH.

Nothing downloaded runs before steps 4 and 5 pass. What was installed is recorded
in `<prefix>/share/starlings/install-manifest`, which `starlings update` and
`starlings uninstall` read.

### Options

Pass options after `sh -s --` (Linux, macOS) or to the script block (Windows):

```bash
curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh -s -- --channel preview
```

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.ps1))) -Channel preview
```

| `install.sh` | `install.ps1` | Effect |
|---|---|---|
| `--channel stable\|preview` | `-Channel` | Which releases to follow (default `stable`) |
| `--version <TAG>` | `-Version` | Install exactly this release |
| `--prefix <DIR>` | `-Prefix` | Install into `<DIR>/bin` |
| `--no-modify-path` | `-NoModifyPath` | Leave shell startup files / the user PATH alone |
| `--dry-run` | `-DryRun` | Print the URLs and destinations; download and write nothing |
| `--signature auto\|require\|skip` | `-Signature` | `require` fails when `cosign` is missing |
| `--provenance auto\|require\|skip` | `-Provenance` | `require` fails when `gh` is missing or signed out |
| `--base-url <URL>` | `-BaseUrl` | Download from a mirror laid out as `<URL>/<tag>/<asset>` |
| `--uninstall [--purge]` | `-Uninstall [-Purge]` | What `starlings uninstall` runs |

`STARLINGS_CHANNEL`, `STARLINGS_PREFIX`, `STARLINGS_INSTALL_BASE_URL` and
`STARLINGS_NO_MODIFY_PATH=1` do the same as the options, for `irm | iex`.

To verify everything, install `cosign` and `gh` (and run `gh auth login`) first
and add `--signature require --provenance require`.

### Check the installer before running it

Every release carries its own `install.sh` and `install.ps1`, signed and attested
like the archives. To run only a verified installer:

```bash
tag=v0.4.0-preview.1   # the release you want
gh release download "$tag" --repo surya-koritala/Starlings --pattern 'install.sh*'
cosign verify-blob --bundle install.sh.sigstore.json \
  --certificate-identity "https://github.com/surya-koritala/Starlings/.github/workflows/release.yml@refs/tags/$tag" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com install.sh
sh install.sh --version "$tag" --signature require --provenance require
```

### Channels

| Channel | Installs | Published by |
|---|---|---|
| `stable` (default) | the newest `vX.Y.Z` release | `release.yml` on a stable tag |
| `preview` | the newest `vX.Y.Z` release or `vX.Y.Z-preview.N` preview build, whichever is newer | `release.yml` on a preview tag |

Both channels publish reproducible, signed and attested archives for every
platform in [SUPPORTED_PLATFORMS.md](SUPPORTED_PLATFORMS.md), from the same
release gates (see [RELEASING.md](../RELEASING.md#preview-builds)). A preview build is a
GitHub prerelease: it carries no desktop installers and makes no production
claim. Releases v0.1.0 to v0.3.0 publish no binaries, so until the first release
with binaries the stable channel stops with "found no published stable release"
and suggests the preview channel.

### Update

```bash
starlings update --check            # is there a newer release on my channel?
starlings update                    # install it, verified like a first install
starlings update --channel preview  # switch channel (kept for later updates)
starlings update --version v0.4.0   # exactly this release, also an older one
```

`starlings update` runs the installer built into the installed binary against its
own installation, so it never executes downloaded code before the new release
passed the checksum and signature checks. It only moves forward: when the newest
release on the channel is older than what is installed, it says so and changes
nothing. A running `starlings.exe` on Windows is renamed aside and replaced; the
old copy is deleted on the next update.

### Uninstall

```bash
starlings uninstall            # programs, license files, PATH entry, install record
starlings uninstall --purge    # also configuration, keys, conversations, database (asks first)
```

Without `--purge`, configuration and data stay for a later reinstall:
`~/.config/starlings` and `~/.local/share/starlings` on Linux,
`~/Library/Application Support/starlings` on macOS and `%APPDATA%\starlings` on
Windows. `--purge` deletes only those default directories; a `data_dir` you set
elsewhere in `config.toml` is listed and left for you to remove. `--dry-run`
prints what either would do.

A `starlings` installed another way says so and names the matching command
(`cargo uninstall starlings-cli`, `docker pull`, `nix profile upgrade`).

## Container image

Every release publishes two images to the GitHub container registry, for
`linux/amd64`:

| Image | Contents |
|---|---|
| `ghcr.io/surya-koritala/starlings:<version>` | `starlings`, `starlings-server` and `starlingsctl`; agents get workspace file tools, commands are refused |
| `ghcr.io/surya-koritala/starlings:<version>-sandbox` | plus bubblewrap and git: agents can run commands in the process sandbox (needs the container options in [SANDBOX.md](SANDBOX.md)) |

`<version>` is the release without the `v` (for example `0.4.0` or
`0.4.0-preview.1`). The moving tags `latest` (newest stable release) and
`preview` (newest preview build) follow the channels; the release notes pin each
image by digest, and [SUPPORTED_PLATFORMS.md](SUPPORTED_PLATFORMS.md#verify-a-published-release)
shows how to verify it.

Run one task on the files in the current directory with a hosted model:

```bash
mkdir -p ~/.starlings-docker
docker run --rm -it --user "$(id -u):$(id -g)" \
  -e STARLINGS_LLM_PROVIDER=anthropic -e STARLINGS_MODEL=claude-haiku-5-5 \
  -e ANTHROPIC_API_KEY \
  -v ~/.starlings-docker:/data -v "$PWD":/work -w /work \
  ghcr.io/surya-koritala/starlings:<version> \
  starlings -c "summarize the README in this directory"
```

An agent's workspace must belong to the user the container runs as, so a host
directory needs `--user` with your own ids and a data directory you own, as
above; without them the agent is refused with "untrusted sandbox workspace must
be owned by the service user". `/data` holds the configuration the entrypoint
writes from `STARLINGS_*` variables, and the database. The image's default user
(10001) suits a named volume, as for the wire server that the SDK, TUI and
desktop app connect to:

```bash
docker run -d --name starlings -p 127.0.0.1:7777:7777 -v starlings-data:/data \
  -e STARLINGS_SERVER_ALLOW_INSECURE_REMOTE=1 \
  ghcr.io/surya-koritala/starlings:<version> starlings-server 0.0.0.0:7777
```

`STARLINGS_SERVER_ALLOW_INSECURE_REMOTE=1` permits the unauthenticated plaintext
listener the container needs to be reachable at all; publish it on loopback only,
as above, or configure TLS and a token ([SERVER_QUICKSTART.md](SERVER_QUICKSTART.md)).
Update by pulling the new tag and recreating the container with the same volume.
To build the image yourself: `docker build -t starlings .` in a checkout, or
`docker compose up` with the repository's `docker-compose.yml`.

## Nix

```bash
nix run github:surya-koritala/Starlings -- --help          # try it
nix profile install github:surya-koritala/Starlings        # install
nix profile upgrade --all                                  # update (or the entry `nix profile list` names)
```

The flake builds the five programs from source with the toolchain pinned in
`rust-toolchain.toml`, linking OpenSSL and SQLCipher from nixpkgs. It declares
x86_64 and aarch64 Linux and macOS; it has been built and run on x86_64 Linux
only. Pin a release with `github:surya-koritala/Starlings/<tag>`.

The flake also has modules (not yet built in CI):

```nix
# NixOS: the programs for every user, and the server as a system service
imports = [ inputs.starlings.nixosModules.default ];
programs.starlings.enable = true;
services.starlings-server = {
  enable = true;
  settings = { llm_provider = "anthropic"; default_model = "claude-haiku-5-5"; };
  environmentFile = "/run/secrets/starlings.env";   # keys and the server token
};

# Home Manager: the programs and your configuration file
imports = [ inputs.starlings.homeManagerModules.default ];
programs.starlings = { enable = true; settings = { display.interface = "plain"; }; };
```

`settings` is written as the configuration file ([CONFIG_REFERENCE.md](CONFIG_REFERENCE.md));
keep keys in the environment file or the keychain, not in the Nix store.

## From source

Needs Rust 1.97 or newer, a C compiler, `make` and `perl` (SQLCipher and its
OpenSSL are compiled in):

```bash
cargo install --locked --git https://github.com/surya-koritala/Starlings starlings-cli
```

That installs `starlings`, `starlings-server` and `starlingsctl` into
`~/.cargo/bin`. From a checkout, `sh scripts/install.sh --from-source` does the
same into `~/.local/bin` and records it for `--uninstall`. The one-line installer
takes this route by itself on Alpine (musl), older glibc and Termux on Android
when a release has no archive for them; those source builds are not tested in CI.

## Size and speed

Measured on the x86_64 Linux release build (thin LTO, symbol tables stripped) on
an Ubuntu 24.04 build host:

| | |
|---|---|
| Download (`starlings-<tag>-x86_64-unknown-linux-gnu.zip`) | 53.7 MB (about 4.3 s at 100 Mbit/s) |
| Installed programs (all five) | 131.7 MB |
| `install.sh` from a local copy of the release, page cache dropped / warm | 1.9 s / 1.7 s |
| `starlings --version`, warm (median of 50) | 1.6 ms |
| `starlings --version`, page cache dropped (median of 7, host under load) | 88 ms |

The same build before stripping and LTO was a 60.7 MB download and 166.8 MB
installed, and `starlings --version` took 5.8 ms warm while it still started the
async runtime before answering.
