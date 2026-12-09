#!/bin/sh
# Build the release binaries for TARGET (x86_64- or aarch64-unknown-linux-musl) inside
# an Alpine container, so they link musl statically, then run each one in a clean
# Alpine container. Used by the release workflow; needs Docker.
#   scripts/build_musl.sh TARGET OUTPUT_DIR
set -eu
target="${1:?target}"
out="${2:?output directory}"
root="$(cd "$(dirname "$0")/.." && pwd)"
toolchain="$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$root/rust-toolchain.toml")"
mkdir -p "$out"
docker run --rm -v "$root:/src" -v "$out:/out" -w /src \
    -e CARGO_TARGET_DIR=/src/target-musl -e SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}" \
    -e RUSTFLAGS="--remap-path-prefix=/src=. -C target-feature=+crt-static" \
    "rust:${toolchain}-alpine" sh -euc "
        apk add --no-cache musl-dev perl make linux-headers >/dev/null
        rustup target add $target >/dev/null
        cargo build --release --locked --target $target -p starlings-cli --bins -p starlings-tui -p coding-agent --bin starlings-code
        for binary in starlings starlings-server starlings-tui starlingsctl starlings-code; do
            cp target-musl/$target/release/\$binary /out/
        done
        chown -R $(id -u):$(id -g) /src/target-musl /out"
for binary in starlings starlings-server starlings-tui starlingsctl starlings-code; do
    docker run --rm -v "$out:/bin-under-test:ro" alpine:3 "/bin-under-test/$binary" --version
done
