#!/usr/bin/env bash
# Type-checks the workspace for Windows and macOS from Linux, as far as can be done
# without their SDKs, to catch code that only builds on one platform.
#
# Usage: scripts/check-platforms.sh
#
# Windows: x86_64-pc-windows-gnu, with mingw's C compiler (x86_64-w64-mingw32-gcc)
# for the C in the tree-sitter grammars.
# macOS: aarch64-apple-darwin. cargo check does not link, so stand-in C tools that
# write empty files let the C build scripts finish. gpui's macOS build script runs
# only on a Mac, so the shader library its crate embeds is given as an empty file.
# Linking and running still need a Mac.
set -euo pipefail
cd "$(dirname "$0")/.."

rustup target add x86_64-pc-windows-gnu aarch64-apple-darwin >/dev/null

echo "== Windows (x86_64-pc-windows-gnu)"
cargo check --workspace --target x86_64-pc-windows-gnu

echo "== macOS (aarch64-apple-darwin)"
tools=$(mktemp -d)
trap 'rm -rf "$tools"' EXIT
cat > "$tools/cc" <<'EOF'
#!/bin/sh
# A C compiler for cargo check only: it writes empty outputs.
out=
while [ $# -gt 0 ]; do
    if [ "$1" = -o ]; then out=$2; shift; fi
    shift
done
if [ -n "$out" ]; then : > "$out"; fi
EOF
cat > "$tools/ar" <<'EOF'
#!/bin/sh
# An archiver for cargo check only: it creates the archives named, empty.
for arg in "$@"; do
    case $arg in *.a) : > "$arg" ;; esac
done
EOF
chmod +x "$tools/cc" "$tools/ar"
export CC_aarch64_apple_darwin="$tools/cc" AR_aarch64_apple_darwin="$tools/ar"

log="$tools/first-check.log"
if cargo check --workspace --target aarch64-apple-darwin 2> "$log"; then
    exit 0
fi
shopt -s nullglob
outs=(target/aarch64-apple-darwin/debug/build/gpui_platform_apple/*/out target/aarch64-apple-darwin/debug/build/gpui_platform_apple-*/out)
if [[ ${#outs[@]} -eq 0 ]]; then
    cat "$log" >&2
    exit 1
fi
for out in "${outs[@]}"; do
    touch "$out/shaders.metallib"
done
cargo check --workspace --target aarch64-apple-darwin
