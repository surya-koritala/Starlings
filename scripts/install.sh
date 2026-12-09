#!/bin/sh
# Starlings installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/surya-koritala/Starlings/main/scripts/install.sh | sh -s -- --channel preview
#
# What it does, in order:
#   1. detects the operating system, CPU architecture and C library;
#   2. finds the newest release on the chosen channel (stable by default);
#   3. downloads `starlings-<tag>-<target>.zip` and `SHA256SUMS` from that release;
#   4. refuses to continue unless the archive's SHA-256 is the one listed;
#   5. verifies the Sigstore signature of `SHA256SUMS` when `cosign` is installed and
#      the GitHub build provenance of the archive when `gh` is installed and signed in;
#   6. checks the archive holds exactly the expected files and that its `starlings`
#      reports the release version, then copies the binaries to `<prefix>/bin`
#      (default `~/.local/bin`);
#   7. adds `<prefix>/bin` to PATH in your shell's startup file unless it is already
#      on PATH (`--no-modify-path` leaves startup files alone).
# Nothing downloaded is executed before steps 4 and 5 passed. `starlings update` and
# `starlings uninstall` run this same script, the copy built into the binary.
#
# Every step is a function and the last line calls main: a truncated download runs nothing.
set -eu

STARLINGS_REPO="${STARLINGS_REPO:-surya-koritala/Starlings}"
# Binaries every release archive contains, exactly. Keep in step with BINARIES in
# scripts/build_cli_archive.py (scripts/tests/test_install_sh.py fails when they differ).
EXPECTED_BINARIES="starlings starlings-code starlings-server starlings-tui starlingsctl"
LICENSE_FILES="LICENSE NOTICE THIRD-PARTY-LICENSES.txt"
MIN_GLIBC="2.35"
MIN_MACOS="13"
MAX_ARCHIVE_BYTES=$((512 * 1024 * 1024))
API_URL="${STARLINGS_INSTALL_API_URL:-https://api.github.com}"
PATH_BEGIN="# >>> starlings installer >>>"
PATH_END="# <<< starlings installer <<<"
PROGRAM="install.sh"

action="install"
channel="${STARLINGS_CHANNEL:-}"
version=""
prefix="${STARLINGS_PREFIX:-${HOME:-}/.local}"
base_url="${STARLINGS_INSTALL_BASE_URL:-}"
signature_mode="auto"
provenance_mode="auto"
modify_path=1
[ "${STARLINGS_NO_MODIFY_PATH:-0}" != 1 ] || modify_path=0
dry_run=0
check_only=0
purge=0
assume_yes=0
workdir=""
target=""
os=""
# Set for platforms whose archive a release may lack (Termux, musl, an older glibc): what
# the release is built from source for when SHA256SUMS does not list the archive.
source_build=""

usage() {
    cat <<EOF
Usage: $PROGRAM [OPTIONS]

Install the prebuilt Starlings command-line binaries for Linux or macOS. Android in
Termux gets the Android archive; musl Linux such as Alpine and glibc older than
$MIN_GLIBC get the static musl archive. Where a release has no such archive, the same
release is built from source with cargo.

OPTIONS:
  --channel <NAME>      stable (default): the newest release;
                        preview: the newest release or preview build
  --version <TAG>       Install exactly this release tag, for example v0.4.0
  --prefix <DIR>        Install under <DIR>/bin (default: ~/.local)
  --no-modify-path      Do not add <DIR>/bin to PATH in shell startup files
  --dry-run             Print what would be downloaded and written; change nothing
  --signature <MODE>    auto (default): verify the Sigstore signature when cosign is
                        installed; require: fail without cosign; skip: checksum only
  --provenance <MODE>   auto (default): verify GitHub build provenance when gh is
                        installed and signed in; require: fail without it; skip
  --base-url <URL>      Download from <URL>/<TAG>/ instead of GitHub Releases
                        (https://, file://, or loopback http://); without --version
                        the newest tag is still looked up on GitHub
  --update              Move an installation to the newest release of its channel
                        (what 'starlings update' runs); with --check, only report
  --uninstall           Remove what a previous run installed; configuration and
                        data stay unless --purge is given
  --purge               With --uninstall: also delete the default configuration and
                        data directories (asks first unless --yes)
  --yes                 Answer yes to the --purge question
  --from-source         Build with cargo from the checkout this script is in
  -h, --help            Print this help

ENVIRONMENT:
  STARLINGS_CHANNEL, STARLINGS_PREFIX, STARLINGS_INSTALL_BASE_URL and
  STARLINGS_NO_MODIFY_PATH=1 do what the options do (useful with curl ... | sh).
  STARLINGS_REPO names the publishing repository (currently $STARLINGS_REPO).
EOF
}

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}
usage_error() {
    printf 'error: %s\n\n' "$*" >&2
    usage >&2
    exit 2
}
have() { command -v "$1" >/dev/null 2>&1; }
source_hint() {
    say "Build from source instead: cargo install --locked --git https://github.com/$STARLINGS_REPO starlings-cli"
}

cleanup() {
    if [ -n "$workdir" ] && [ -d "$workdir" ]; then
        rm -rf -- "$workdir"
    fi
}

parse_args() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --channel | --version | --prefix | --base-url | --signature | --provenance)
                [ "$#" -ge 2 ] || usage_error "$1 needs a value"
                case "$1" in
                    --channel) channel="$2" ;;
                    --version) version="$2" ;;
                    --prefix) prefix="$2" ;;
                    --base-url) base_url="$2" ;;
                    --signature) signature_mode="$2" ;;
                    --provenance) provenance_mode="$2" ;;
                esac
                shift 2
                ;;
            --channel=* | --version=* | --prefix=* | --base-url=* | --signature=* | --provenance=*)
                parse_args "${1%%=*}" "${1#*=}"
                shift
                ;;
            --no-modify-path) modify_path=0 && shift ;;
            --dry-run) dry_run=1 && shift ;;
            --check) check_only=1 && shift ;;
            --update) action="update" && shift ;;
            --uninstall) action="uninstall" && shift ;;
            --purge) purge=1 && shift ;;
            --yes | -y) assume_yes=1 && shift ;;
            --from-source) action="source" && shift ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) usage_error "unrecognized argument '$1'" ;;
        esac
    done
}

check_repo() {
    case "$1" in
        */*/* | /* | */ | *[!A-Za-z0-9._/-]* | [!A-Za-z0-9]*) die "STARLINGS_REPO must look like owner/name, got '$1'" ;;
        */*) ;;
        *) die "STARLINGS_REPO must look like owner/name, got '$1'" ;;
    esac
}

validate_args() {
    case "$signature_mode" in auto | require | skip) ;; *) usage_error "--signature must be auto, require or skip" ;; esac
    case "$provenance_mode" in auto | require | skip) ;; *) usage_error "--provenance must be auto, require or skip" ;; esac
    case "$channel" in "" | stable | preview) ;; *) usage_error "--channel must be stable or preview, got '$channel'" ;; esac
    [ "$check_only" -eq 0 ] || [ "$action" = update ] || usage_error "--check needs --update"
    [ "$purge" -eq 0 ] || [ "$action" = uninstall ] || usage_error "--purge needs --uninstall"
    check_repo "$STARLINGS_REPO"
    if [ -n "$version" ]; then
        case "$version" in v[0-9]*) ;; *) usage_error "--version must be a release tag such as v0.4.0, got '$version'" ;; esac
        case "$version" in *[!A-Za-z0-9._+-]*) usage_error "--version contains unsupported characters: '$version'" ;; esac
    fi
    [ -n "$prefix" ] || die "no install prefix: HOME is unset, pass --prefix <DIR>"
    case "$prefix" in /*) ;; *) die "--prefix must be an absolute path, got '$prefix'" ;; esac
    # The prefix goes into PATH and, in double quotes, into shell startup files.
    case "$prefix" in *[:\"\$\`\\]*) die "--prefix must not contain : \" \$ \` or \\" ;; esac
    while [ "${prefix%/}" != "$prefix" ]; do prefix="${prefix%/}"; done
    [ -n "$prefix" ] || die "refusing to install into the filesystem root"
    bin_dir="$prefix/bin"
    doc_dir="$prefix/share/doc/starlings"
    manifest_dir="$prefix/share/starlings"
    manifest="$manifest_dir/install-manifest"
}

# receipt_values <key>: every value recorded for <key> in the install manifest, one per line.
receipt_values() {
    [ ! -f "$manifest" ] || sed -n "s/^$1=//p" "$manifest"
}
receipt_value() { receipt_values "$1" | sed -n 1p; }

# ---------------------------------------------------------------- platforms --

detect_target() {
    os="${STARLINGS_INSTALL_TEST_OS:-$(uname -s)}"
    machine="${STARLINGS_INSTALL_TEST_ARCH:-$(uname -m)}"
    termux=0
    if [ -n "${TERMUX_VERSION:-}" ] || [ "${STARLINGS_INSTALL_TEST_OS:-$(uname -o 2>/dev/null || true)}" = Android ]; then
        termux=1
    fi
    case "$machine" in
        x86_64 | amd64) arch="x86_64" ;;
        aarch64 | arm64) arch="aarch64" ;;
        *) die "no prebuilt archive for CPU architecture '$machine' (published: x86_64, aarch64).
  $(source_hint)" ;;
    esac
    if [ "$termux" -eq 1 ]; then
        source_build="Android (Termux)"
        target="${arch}-linux-android"
        return 0
    fi
    case "$os" in
        Linux) detect_linux ;;
        Darwin) detect_macos ;;
        MINGW* | MSYS* | CYGWIN* | Windows_NT)
            die "on Windows use the PowerShell installer:
  irm https://raw.githubusercontent.com/$STARLINGS_REPO/main/scripts/install.ps1 | iex" ;;
        *) die "no prebuilt archive for $os (published: Linux, macOS, Windows).
  $(source_hint)" ;;
    esac
}

detect_linux() {
    libc="${STARLINGS_INSTALL_TEST_LIBC:-$(detect_libc)}"
    case "$libc" in
        glibc-*)
            if ! version_at_least "${libc#glibc-}" "$MIN_GLIBC"; then
                # The static musl build needs no glibc at all.
                source_build="glibc ${libc#glibc-} (the glibc binaries need glibc $MIN_GLIBC or newer)"
                target="${arch}-unknown-linux-musl"
                return 0
            fi
            ;;
        musl)
            source_build="the musl C library (for example Alpine)"
            target="${arch}-unknown-linux-musl"
            return 0
            ;;
        *) warn "could not determine the C library; continuing on the assumption of glibc >= $MIN_GLIBC" ;;
    esac
    target="${arch}-unknown-linux-gnu"
}

detect_libc() {
    if have getconf && reported_libc="$(getconf GNU_LIBC_VERSION 2>/dev/null)"; then
        say "glibc-${reported_libc##* }"
    elif { have ldd && ldd --version 2>&1 | grep -qi musl; } || ls /lib/ld-musl-* >/dev/null 2>&1; then
        say "musl"
    else
        say "unknown"
    fi
}

detect_macos() {
    # An x86_64 shell under Rosetta on Apple Silicon still gets the native build.
    if [ "$arch" = x86_64 ] &&
        [ "${STARLINGS_INSTALL_TEST_ROSETTA:-$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)}" = 1 ]; then
        arch="aarch64"
    fi
    macos="${STARLINGS_INSTALL_TEST_MACOS:-$(sw_vers -productVersion 2>/dev/null || echo unknown)}"
    if [ "$macos" != unknown ] && ! version_at_least "$macos" "$MIN_MACOS.0"; then
        die "this Mac runs macOS $macos; the prebuilt binaries need macOS $MIN_MACOS or newer. $(source_hint)"
    fi
    target="${arch}-apple-darwin"
}

# version_at_least <have> <need>: dotted numeric comparison of the first two fields.
version_at_least() {
    have_major="${1%%.*}"
    have_minor="${1#"$have_major"}"
    have_minor="${have_minor#.}"
    have_minor="${have_minor%%.*}"
    need_major="${2%%.*}"
    need_minor="${2#*.}"
    need_minor="${need_minor%%.*}"
    case "$have_major$have_minor" in *[!0-9]* | "") return 0 ;; esac
    [ "$have_major" -gt "$need_major" ] ||
        { [ "$have_major" -eq "$need_major" ] && [ "${have_minor:-0}" -ge "$need_minor" ]; }
}

# tag_newer <a> <b>: true when release tag <a> sorts after <b> by semantic versioning.
tag_newer() {
    printf '%s\n%s\n' "$1" "$2" | awk '
        function parse(tag, part,   dash, core) {
            sub(/^v/, "", tag); dash = index(tag, "-"); part[4] = ""
            if (dash) { part[4] = substr(tag, dash + 1); tag = substr(tag, 1, dash - 1) }
            split(tag, core, "."); part[1] = core[1] + 0; part[2] = core[2] + 0; part[3] = core[3] + 0
        }
        NR == 1 { parse($0, a) }
        NR == 2 { parse($0, b) }
        END {
            for (i = 1; i <= 3; i++) if (a[i] != b[i]) exit !(a[i] > b[i])
            if (a[4] == b[4] || a[4] != "" && b[4] == "") exit 1
            if (a[4] == "") exit 0
            na = split(a[4], x, "."); nb = split(b[4], y, ".")
            for (i = 1; i <= na && i <= nb; i++) {
                if (x[i] == y[i]) continue
                if (x[i] ~ /^[0-9]+$/ && y[i] ~ /^[0-9]+$/) exit !(x[i] + 0 > y[i] + 0)
                exit !(x[i] > y[i])
            }
            exit !(na > nb)
        }'
}

# ----------------------------------------------------------------- download --

# Transport rules: HTTPS for anything remote. file:// and loopback http:// exist for
# mirrors on the same machine and for the offline tests.
check_url() {
    case "$1" in
        https://* | file:///*) ;;
        http://127.0.0.1[:/]* | http://localhost[:/]* | http://\[::1\][:/]*) ;;
        http://*) die "refusing plain http:// download from a non-loopback host: $1" ;;
        *) die "download locations must start with https://, file:/// or loopback http://, got '$1'" ;;
    esac
}

fetch() {
    # fetch <url> <destination>
    case "$1" in https://*) protocols="=https" ;; file://*) protocols="=file" ;; *) protocols="=http" ;; esac
    curl --proto "$protocols" --tlsv1.2 --fail --silent --show-error --location \
        --proto-redir "=https" --retry 3 --max-filesize "$MAX_ARCHIVE_BYTES" \
        --output "$2" "$1"
}

# Tags a channel installs: stable takes vX.Y.Z; preview also takes vX.Y.Z-preview.N.
channel_pattern() {
    if [ "$channel" = preview ]; then
        say '^v[0-9]+\.[0-9]+\.[0-9]+(-preview\.[0-9]+)?$'
    else
        say '^v[0-9]+\.[0-9]+\.[0-9]+$'
    fi
}

# resolve_channel: the newest published tag on $channel. GitHub lists releases newest
# first and never shows drafts to anonymous callers.
resolve_channel() {
    listing="$workdir/releases"
    if fetch "$API_URL/repos/$STARLINGS_REPO/releases" "$listing" 2>/dev/null; then
        awk '{ gsub(/[,{]/, "\n"); print }' "$listing" |
            sed -n 's/^[[:space:]]*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*$/\1/p' |
            grep -E "$(channel_pattern)" | sed -n 1p
    elif [ "$API_URL" = "https://api.github.com" ] &&
        fetch "https://github.com/$STARLINGS_REPO/releases.atom" "$listing" 2>/dev/null; then
        # The API allows 60 anonymous requests an hour; the release feed is not limited.
        awk '{ gsub(/[<>"]/, "\n"); print }' "$listing" |
            sed -n 's#^https://github.com/.*/releases/tag/\(v[^/]*\)$#\1#p' |
            grep -E "$(channel_pattern)" | sed -n 1p
    fi
}

# expected_sha256 <manifest> <file name>: the one digest listed for the name.
# Whether the SHA256SUMS file $1 has a row for $2.
lists_file() {
    while IFS= read -r line || [ -n "$line" ]; do
        listed="${line#* }"
        listed="${listed# }"
        listed="${listed#\*}"
        listed="${listed#./}"
        [ "$listed" != "$2" ] || return 0
    done <"$1"
    return 1
}

expected_sha256() {
    found=""
    while IFS= read -r line || [ -n "$line" ]; do
        listed="${line#* }"
        listed="${listed# }"
        listed="${listed#\*}"
        listed="${listed#./}"
        if [ "$listed" = "$2" ]; then
            [ -z "$found" ] || die "SHA256SUMS lists $2 more than once; refusing to install"
            found="${line%% *}"
        fi
    done <"$1"
    [ -n "$found" ] || die "SHA256SUMS does not list $2; refusing to install"
    case "$found" in *[!0-9a-f]*) die "SHA256SUMS has a malformed digest for $2; refusing to install" ;; esac
    [ "${#found}" -eq 64 ] || die "SHA256SUMS has a malformed digest for $2; refusing to install"
    say "$found"
}

sha256_of() {
    if have sha256sum; then
        sha256sum -- "$1" | cut -d' ' -f1
    elif have shasum; then
        shasum -a 256 -- "$1" | cut -d' ' -f1
    else
        die "need sha256sum or shasum to verify the download"
    fi
}

# The workflow whose keyless identity signs a release: release candidates are
# re-signed by the Phase 1 promotion workflow (docs/LINUX_CLI_RC.md).
signing_workflow() {
    case "$version" in
        *-rc.*) say "phase1-promotion-qualification.yml" ;;
        *) say "release.yml" ;;
    esac
}

verify_signature() {
    # verify_signature <SHA256SUMS> <release url>
    if [ "$signature_mode" = skip ]; then
        say "Signature check skipped (--signature skip)."
        return 0
    fi
    if ! have cosign; then
        [ "$signature_mode" = auto ] || die "--signature require was given but cosign is not installed.
  Install it from https://docs.sigstore.dev/cosign/system_config/installation/ and retry."
        say "cosign is not installed: the Sigstore signature was NOT checked."
        say "  The SHA-256 check detects a corrupted download, not a replaced release."
        return 0
    fi
    identity="https://github.com/$STARLINGS_REPO/.github/workflows/$(signing_workflow)@refs/tags/$version"
    fetch "$2/SHA256SUMS.sigstore.json" "$1.sigstore.json" ||
        die "cosign is installed but the release has no SHA256SUMS.sigstore.json; refusing to install.
  Pass --signature skip to accept checksum-only verification."
    cosign verify-blob --bundle "$1.sigstore.json" --certificate-identity "$identity" \
        --certificate-oidc-issuer https://token.actions.githubusercontent.com \
        "$1" >/dev/null 2>"$workdir/cosign.log" || {
        cat "$workdir/cosign.log" >&2
        die "Sigstore verification of SHA256SUMS failed for identity
  $identity
  Nothing was installed."
    }
    say "Sigstore signature of SHA256SUMS verified ($(signing_workflow)@$version)."
}

verify_provenance() {
    # verify_provenance <archive>
    [ "$provenance_mode" != skip ] || return 0
    if ! have gh || ! gh auth status >/dev/null 2>&1; then
        [ "$provenance_mode" = auto ] ||
            die "--provenance require was given but gh is not installed or not signed in (gh auth login)."
        say "gh is not installed or not signed in: GitHub build provenance was NOT checked."
        return 0
    fi
    workflow="$STARLINGS_REPO/.github/workflows/$(signing_workflow)"
    gh attestation verify "$1" --repo "$STARLINGS_REPO" --signer-workflow "$workflow" \
        --source-ref "refs/tags/$version" --deny-self-hosted-runners >/dev/null 2>"$workdir/gh.log" || {
        cat "$workdir/gh.log" >&2
        die "GitHub build provenance of $(basename "$1") did not verify against $workflow@$version.
  Nothing was installed."
    }
    say "GitHub build provenance verified ($(signing_workflow)@$version)."
}

zip_listing() {
    if have unzip; then
        unzip -Z1 -- "$1" | LC_ALL=C sort
    elif have python3; then
        python3 -I -c 'import sys, zipfile
print("\n".join(sorted(zipfile.ZipFile(sys.argv[1]).namelist())))' "$1"
    else
        die "need unzip (or python3) to unpack the archive"
    fi
}

sorted_words() { for word in "$@"; do say "$word"; done | LC_ALL=C sort | tr '\n' ' '; }

# extract <archive> <directory>: exactly the expected binaries, plus the three license
# files or none of them, all at the top level; anything else is refused.
extract() {
    listing="$(zip_listing "$1" | tr '\n' ' ')" || die "the downloaded archive is not a readable zip file"
    # shellcheck disable=SC2086 # word lists by design
    binaries_only="$(sorted_words $EXPECTED_BINARIES)"
    # shellcheck disable=SC2086
    with_licenses="$(sorted_words $EXPECTED_BINARIES $LICENSE_FILES)"
    if [ "$listing" != "$binaries_only" ] && [ "$listing" != "$with_licenses" ]; then
        die "the archive does not contain exactly the expected files; refusing to install.
  expected: ${with_licenses}(the license files are optional)
  found:    $listing"
    fi
    if have unzip; then
        unzip -q -- "$1" -d "$2"
    else
        python3 -I -c 'import sys, zipfile
zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])' "$1" "$2"
    fi
    for name in $listing; do
        if [ ! -f "$2/$name" ] || [ -L "$2/$name" ]; then
            die "archive entry $name is not a regular file; refusing to install"
        fi
    done
}

# ------------------------------------------------------------------ install --

place_files() {
    # place_files <unpacked directory>
    mkdir -p -- "$bin_dir" "$manifest_dir"
    for name in $EXPECTED_BINARIES; do
        staged="$bin_dir/.$name.starlings-install.$$"
        cp -- "$1/$name" "$staged"
        chmod 0755 "$staged"
        mv -f -- "$staged" "$bin_dir/$name"
    done
    if [ -f "$1/LICENSE" ]; then
        mkdir -p -- "$doc_dir"
        for name in $LICENSE_FILES; do
            cp -- "$1/$name" "$doc_dir/$name"
            chmod 0644 "$doc_dir/$name"
        done
    fi
    say "Installed $EXPECTED_BINARIES into $bin_dir"
}

write_manifest() {
    # write_manifest <version label> <startup files changed, one per line>
    {
        say "version=$1"
        say "channel=${channel:-stable}"
        say "repository=$STARLINGS_REPO"
        say "target=$target"
        [ -z "$base_url" ] || say "base_url=$base_url"
        printf '%s\n' "$2" | sed -n 's/^\(.\)/path_rc=\1/p'
        for name in $EXPECTED_BINARIES; do
            [ ! -f "$bin_dir/$name" ] || say "file=$bin_dir/$name"
        done
        for name in $LICENSE_FILES; do
            [ ! -f "$doc_dir/$name" ] || say "file=$doc_dir/$name"
        done
    } >"$manifest.$$"
    mv -f -- "$manifest.$$" "$manifest"
}

# The startup files to change for the login shell, one per line.
startup_files() {
    case "${SHELL:-}" in
        */zsh) say "${ZDOTDIR:-$HOME}/.zshrc" ;;
        */bash)
            say "$HOME/.bashrc"
            if [ -f "$HOME/.bash_profile" ]; then
                say "$HOME/.bash_profile"
            elif [ -f "$HOME/.bash_login" ]; then
                say "$HOME/.bash_login"
            else
                say "$HOME/.profile"
            fi
            ;;
        */fish) say "${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/starlings.fish" ;;
        *) say "$HOME/.profile" ;;
    esac
}

on_path() {
    case ":${PATH:-}:" in *":$bin_dir:"* | *":$bin_dir/:"*) return 0 ;; *) return 1 ;; esac
}

# add_to_path: print the startup files that now put $bin_dir on PATH, one per line.
add_to_path() {
    { [ "$modify_path" -eq 1 ] && ! on_path; } || return 0
    shown="$bin_dir"
    case "$bin_dir" in "$HOME"/*) shown="\$HOME/${bin_dir#"$HOME"/}" ;; esac
    startup_files | while IFS= read -r rc; do
        if [ ! -f "$rc" ] || ! grep -qF "$PATH_BEGIN" "$rc"; then
            case "$rc" in
                *.fish) line="fish_add_path --path \"$shown\"" ;;
                *) line="case \":\$PATH:\" in *\":$shown:\"*) ;; *) export PATH=\"$shown:\$PATH\" ;; esac" ;;
            esac
            mkdir -p -- "$(dirname -- "$rc")"
            printf '\n%s\n%s\n%s\n' "$PATH_BEGIN" "$line" "$PATH_END" >>"$rc"
        fi
        say "$rc"
    done
}

# remove_from_path <startup file>: delete the block this installer added, nothing else.
remove_from_path() {
    { [ -f "$1" ] && grep -qF "$PATH_BEGIN" "$1"; } || return 0
    awk -v begin="$PATH_BEGIN" -v end="$PATH_END" '
        $0 == begin { skip = 1; if (held) held = 0; next }
        skip { if ($0 == end) skip = 0; next }
        held { print ""; held = 0 }
        $0 == "" { held = 1; next }
        { print }
        END { if (held) print "" }' "$1" >"$workdir/rc"
    if [ ! -s "$workdir/rc" ] && [ "${1%.fish}" != "$1" ]; then
        rm -f -- "$1"
    else
        # Rewrite in place: keeps the file's mode, owner and any symlink to it.
        cat "$workdir/rc" >"$1"
    fi
    say "Removed the PATH entry from $1"
}

after_install() {
    say ""
    say "Installed: $reported"
    if [ -n "$changed_rc" ]; then
        say "Added $bin_dir to PATH in: $(printf '%s' "$changed_rc" | tr '\n' ' ')"
        say "Open a new terminal to use it, or run: export PATH=\"$bin_dir:\$PATH\""
    elif ! on_path; then
        say "$bin_dir is not on your PATH. Add it: export PATH=\"$bin_dir:\$PATH\""
    fi
    if [ "$os" = Linux ] && ! have bwrap; then
        say ""
        say "Note: bubblewrap (bwrap) is not installed. Agents can read and edit files in their"
        say "workspace, but every command they try is refused until it is (docs/SANDBOX.md)."
    fi
    say ""
    say "Next: starlings --help, and docs/QUICKSTART.md to point Starlings at a model."
    say "Update with 'starlings update'; remove with 'starlings uninstall'."
}

install_release() {
    detect_target
    have curl || [ "$dry_run" -eq 1 ] || die "curl is required to download the release"
    [ -z "$base_url" ] || check_url "$base_url"
    check_url "$API_URL"
    channel="${channel:-$(receipt_value channel)}"
    channel="${channel:-stable}"
    workdir="$(mktemp -d "${TMPDIR:-/tmp}/starlings-install.XXXXXXXX")"
    if [ -z "$version" ]; then
        version="$(resolve_channel)"
        if [ -z "$version" ]; then
            [ "$channel" = preview ] || say "Try the preview channel: --channel preview" >&2
            die "found no published $channel release of $STARLINGS_REPO. $(source_hint)"
        fi
    fi
    installed="$(receipt_value version)"
    if [ "$action" = update ] && [ "$installed" = "$version" ]; then
        say "Starlings $installed is the newest $channel release; nothing to do."
        return 0
    elif [ "$action" = update ] && [ -z "$explicit_version" ] && ! tag_newer "$version" "$installed"; then
        say "Starlings $installed is newer than $version, the newest $channel release; nothing to do."
        say "Install $version anyway with: starlings update --version $version"
        return 0
    elif [ "$check_only" -eq 1 ]; then
        say "Update available: $installed -> $version ($channel channel). Run: starlings update"
        return 0
    fi
    archive_name="starlings-${version}-${target}.zip"
    if [ -n "$base_url" ]; then
        release_url="${base_url%/}/$version"
    else
        release_url="https://github.com/$STARLINGS_REPO/releases/download/$version"
    fi
    if [ "$dry_run" -eq 1 ] && [ -n "$source_build" ]; then
        say "would download $release_url/$archive_name when the release lists it in SHA256SUMS; otherwise:"
        install_from_git
        return 0
    fi
    if [ "$dry_run" -eq 1 ]; then
        say "Dry run: nothing will be downloaded or written."
        say "would download $release_url/$archive_name"
        say "would download $release_url/SHA256SUMS"
        say "would verify the archive's SHA-256 against SHA256SUMS before unpacking"
        say "would verify signatures: --signature $signature_mode, --provenance $provenance_mode"
        say "would install into $bin_dir: $EXPECTED_BINARIES"
        say "would record the installation in $manifest"
        return 0
    fi

    say "Downloading Starlings $version for $target ..."
    if ! fetch "$release_url/SHA256SUMS" "$workdir/SHA256SUMS"; then
        [ -n "$explicit_version" ] || [ "$channel" = preview ] ||
            say "Try the preview channel: curl -fsSL <installer URL> | sh -s -- --channel preview" >&2
        die "could not download $release_url/SHA256SUMS
  Release $version may publish no binaries (releases before v0.4.0 have none). $(source_hint)"
    fi
    if [ -n "$source_build" ] && ! lists_file "$workdir/SHA256SUMS" "$archive_name"; then
        say "Release $version publishes no archive for $target."
        install_from_git
        return 0
    fi
    fetch "$release_url/$archive_name" "$workdir/$archive_name" ||
        die "could not download $release_url/$archive_name
  Release $version may not publish an archive for $target. $(source_hint)"
    [ -s "$workdir/$archive_name" ] || die "the downloaded archive is empty; refusing to install"
    expected="$(expected_sha256 "$workdir/SHA256SUMS" "$archive_name")"
    actual="$(sha256_of "$workdir/$archive_name")"
    [ "$actual" = "$expected" ] || die "SHA-256 mismatch for $archive_name; refusing to install.
  expected: $expected
  actual:   $actual
  The download is corrupt or was altered. Nothing was installed."
    say "SHA-256 verified: $actual"
    verify_signature "$workdir/SHA256SUMS" "$release_url"
    verify_provenance "$workdir/$archive_name"

    mkdir "$workdir/unpacked"
    extract "$workdir/$archive_name" "$workdir/unpacked"
    reported="$("$workdir/unpacked/starlings" --version 2>&1)" ||
        die "the downloaded binary does not run on this system; nothing was installed:
  $reported"
    [ "$reported" = "starlings ${version#v}" ] ||
        die "the archive for $version reports '$reported'; refusing to install"
    kept_rc="$(receipt_values path_rc)"
    place_files "$workdir/unpacked"
    changed_rc=""
    [ "$action" != install ] || changed_rc="$(add_to_path)"
    write_manifest "$version" "$(printf '%s\n%s\n' "$kept_rc" "$changed_rc" | sed '/^$/d' | sort -u)"
    after_install
}

# The build tools a source build needs that are not installed, space separated.
missing_build_tools() {
    missing=""
    for tool in cargo cc git make perl; do
        have "$tool" || missing="$missing $tool"
    done
    say "${missing# }"
}

# Install the build tools where that needs no administrator (Termux); elsewhere say how.
ensure_build_tools() {
    missing="$(missing_build_tools)"
    [ -n "$missing" ] || return 0
    if [ "$termux" -eq 1 ] && have pkg; then
        say "Installing build tools with pkg: rust clang make perl git binutils"
        pkg install -y rust clang make perl git binutils ||
            die "pkg could not install the build tools; install them and run this again"
    elif have apk; then
        die "these build tools are missing: $missing. Install them and run this again:
  apk add cargo rust build-base perl git linux-headers"
    else
        die "these build tools are missing: $missing. Install the Rust toolchain (https://rustup.rs),
  a C compiler, make, perl and git, then run this again."
    fi
}

# install_from_git: build release $version with cargo, for platforms with no archive.
# The source is the release tag of the publishing repository, fetched by cargo over
# HTTPS; the build is recorded like an archive install, so 'starlings update' and
# 'starlings uninstall' work on it.
install_from_git() {
    say "There is no prebuilt archive for $source_build here: Starlings $version is built from source."
    if [ "$dry_run" -eq 1 ]; then
        say "Dry run: nothing will be built or written."
        missing="$(missing_build_tools)"
        [ -z "$missing" ] || say "would need these build tools first: $missing"
        say "would run: cargo install --locked --git https://github.com/$STARLINGS_REPO --tag $version starlings-cli --root $prefix"
        say "would record the installation in $manifest"
        return 0
    fi
    ensure_build_tools
    say "Building (this takes several minutes) ..."
    cargo install --locked --git "https://github.com/$STARLINGS_REPO" --tag "$version" starlings-cli --root "$prefix" ||
        die "the source build failed; the installation was not changed"
    reported="$("$bin_dir/starlings" --version 2>&1)" ||
        die "the built binary does not run on this system:
  $reported"
    [ "$reported" = "starlings ${version#v}" ] ||
        die "the build of $version reports '$reported'; the installation was not recorded"
    mkdir -p -- "$manifest_dir"
    kept_rc="$(receipt_values path_rc)"
    changed_rc=""
    [ "$action" != install ] || changed_rc="$(add_to_path)"
    write_manifest "$version" "$(printf '%s\n%s\n' "$kept_rc" "$changed_rc" | sed '/^$/d' | sort -u)"
    after_install
}

install_from_source() {
    detect_target
    root="$(cd -- "$(dirname -- "$0")/.." 2>/dev/null && pwd)" || root=""
    [ -f "$root/crates/cli/Cargo.toml" ] ||
        die "--from-source must be run as a file from a Starlings checkout:
  git clone https://github.com/$STARLINGS_REPO.git && sh Starlings/scripts/install.sh --from-source"
    if [ "$dry_run" -eq 1 ]; then
        say "Dry run: nothing will be built or written."
        say "would run: cargo install --locked --path $root/crates/cli --root $prefix"
        return 0
    fi
    have cargo || die "cargo is not installed. Install the Rust toolchain from https://rustup.rs and retry."
    cargo install --locked --path "$root/crates/cli" --root "$prefix"
    mkdir -p -- "$manifest_dir"
    changed_rc="$(add_to_path)"
    write_manifest source "$changed_rc"
    reported="$("$bin_dir/starlings" --version 2>&1)" || reported="starlings (does not run)"
    after_install
}

# ---------------------------------------------------------------- uninstall --

confirm() {
    [ "$assume_yes" -eq 0 ] || return 0
    (: </dev/tty) 2>/dev/null ||
        die "--purge deletes data and needs confirmation: run it in a terminal or add --yes"
    printf '%s [y/N] ' "$1" >/dev/tty
    read -r answer </dev/tty || answer=""
    case "$answer" in y | Y | yes | YES) return 0 ;; *) return 1 ;; esac
}

# The default configuration and data directories, one per line.
data_dirs() {
    if [ "${STARLINGS_INSTALL_TEST_OS:-$(uname -s)}" = Darwin ]; then
        say "$HOME/Library/Application Support/starlings"
    else
        say "${XDG_CONFIG_HOME:-$HOME/.config}/starlings"
        say "${XDG_DATA_HOME:-$HOME/.local/share}/starlings"
    fi
}

remove_file() {
    if [ "$dry_run" -eq 1 ]; then say "would remove $1"; else rm -f -- "$1" && say "Removed $1"; fi
}

uninstall() {
    [ "$dry_run" -eq 0 ] || say "Dry run: nothing will be removed."
    workdir="$(mktemp -d "${TMPDIR:-/tmp}/starlings-install.XXXXXXXX")"
    removed=0
    # Only the files this installer writes, at the paths it writes them to: an edited
    # manifest cannot name anything else.
    for name in $EXPECTED_BINARIES; do
        if [ -f "$bin_dir/$name" ] || [ -L "$bin_dir/$name" ]; then
            remove_file "$bin_dir/$name"
            removed=$((removed + 1))
        fi
    done
    for name in $LICENSE_FILES; do
        [ ! -f "$doc_dir/$name" ] || remove_file "$doc_dir/$name"
    done
    receipt_values path_rc | while IFS= read -r rc; do
        case "$rc" in
            "$HOME"/*)
                if [ "$dry_run" -eq 1 ]; then say "would remove the PATH entry from $rc"; else remove_from_path "$rc"; fi
                ;;
        esac
    done
    if [ -f "$manifest" ]; then
        remove_file "$manifest"
        [ "$dry_run" -eq 1 ] || rmdir -- "$manifest_dir" "$doc_dir" "$prefix/share/doc" 2>/dev/null || true
    fi
    [ "$removed" -gt 0 ] || say "No Starlings binaries found under $bin_dir."
    if [ "$purge" -eq 0 ]; then
        say "Configuration and data were left in place:"
        data_dirs | sed 's/^/  /'
        say "Delete them too with: starlings uninstall --purge"
        return 0
    fi
    say "--purge deletes the configuration, keys, conversations and database in:"
    data_dirs | sed 's/^/  /'
    [ "$dry_run" -eq 0 ] || return 0
    confirm "Delete them?" || die "kept the configuration and data; the binaries were removed"
    data_dirs | while IFS= read -r dir; do
        case "$dir" in */starlings) [ ! -d "$dir" ] || { rm -rf -- "$dir" && say "Deleted $dir"; } ;; esac
    done
    say "A data_dir set to another directory in config.toml is not deleted; remove it yourself."
}

main() {
    trap cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    parse_args "$@"
    explicit_version="$version"
    validate_args
    case "$action" in
        uninstall) uninstall ;;
        source) install_from_source ;;
        update)
            [ -f "$manifest" ] || die "no installation is recorded in $manifest"
            [ "$(receipt_value version)" != source ] ||
                die "this installation was built from source; update the checkout and run install.sh --from-source"
            STARLINGS_REPO="$(receipt_value repository)"
            STARLINGS_REPO="${STARLINGS_REPO:-surya-koritala/Starlings}"
            check_repo "$STARLINGS_REPO"
            base_url="${base_url:-$(receipt_value base_url)}"
            install_release
            ;;
        install) install_release ;;
    esac
}

main "$@"
