#!/usr/bin/env bash
# Builds imutlet-server for the machines the app connects to over ssh, and puts each
# next to the app as imutlet-server-<rust target>, where the app looks for a server
# to upload to a machine of that kind.
#
# Usage: scripts/build-servers.sh [--release] [RUST_TARGET...]
# The default targets are Linux on x86_64 and on aarch64, linked statically against
# musl so that they run whatever C library the remote machine has.
set -euo pipefail
cd "$(dirname "$0")/.."

profile=debug
cargo_profile=()
if [[ "${1:-}" == --release ]]; then
    profile=release
    cargo_profile=(--release)
    shift
fi
targets=("$@")
if [[ ${#targets[@]} -eq 0 ]]; then
    targets=(x86_64-unknown-linux-musl aarch64-unknown-linux-musl)
fi

# rust-lld links the musl targets with the C runtime Rust ships for them, so no
# cross C toolchain is needed. Set the variables to use another linker.
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=${CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER:-rust-lld}
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:-rust-lld}
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=${CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER:-rust-lld}

mkdir -p "target/$profile"
for target in "${targets[@]}"; do
    rustup target add "$target" >/dev/null
    cargo build -p imutlet_remote --bin imutlet-server --target "$target" "${cargo_profile[@]}"
    cp "target/$target/$profile/imutlet-server" "target/$profile/imutlet-server-$target"
    echo "target/$profile/imutlet-server-$target"
done
