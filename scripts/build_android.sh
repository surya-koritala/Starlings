#!/bin/sh
# Build the release binaries for TARGET (aarch64- or x86_64-linux-android) with the
# Android NDK named by ANDROID_NDK_HOME (or ANDROID_NDK_LATEST_HOME, as on GitHub's
# Ubuntu runners), for Termux. Android API level 24, the oldest Termux supports.
#   scripts/build_android.sh TARGET OUTPUT_DIR
set -eu
target="${1:?target}"
out="${2:?output directory}"
ndk="${ANDROID_NDK_HOME:-${ANDROID_NDK_LATEST_HOME:?set ANDROID_NDK_HOME}}"
bin="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
variable="$(printf '%s' "$target" | tr 'a-z-' 'A-Z_')"
lower="$(printf '%s' "$target" | tr '-' '_')"
export "CC_$lower=$bin/${target}24-clang" "AR_$lower=$bin/llvm-ar" \
    "CARGO_TARGET_${variable}_LINKER=$bin/${target}24-clang"
rustup target add "$target" >/dev/null
cargo build --release --locked --target "$target" -p starlings-cli --bins -p starlings-tui -p coding-agent --bin starlings-code
mkdir -p "$out"
for binary in starlings starlings-server starlings-tui starlingsctl starlings-code; do
    cp "target/$target/release/$binary" "$out/"
done
