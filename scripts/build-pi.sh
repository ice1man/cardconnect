#!/bin/sh
# Cross-compile a static release binary for the CardputerZero.
# Usage: scripts/build-pi.sh [aarch64|armv7]   (default aarch64; check `uname -m` on the device)
#
# Needs: rustup target for the arch (musl), and an upstream clang + llvm-ar for ring's C code.
# Linking uses rust-lld with Rust's bundled musl startup files, so no target sysroot is needed.
set -eu
arch=${1:-aarch64}
case $arch in
  aarch64) target=aarch64-unknown-linux-musl; ctarget=aarch64-linux-musl ;;
  armv7)   target=armv7-unknown-linux-musleabihf; ctarget=armv7-linux-musleabihf ;;
  *) echo "unknown arch $arch" >&2; exit 1 ;;
esac
llvm=${LLVM_BIN:-$(ls -d /usr/lib/llvm-*/bin 2>/dev/null | sort -V | tail -1)}
[ -x "$llvm/clang" ] || { echo "set LLVM_BIN to a directory with clang and llvm-ar" >&2; exit 1; }
rustup target add "$target" >/dev/null
tvar=$(echo "$target" | tr 'a-z-' 'A-Z_')
lvar=$(echo "$target" | tr '-' '_')
cd "$(dirname "$0")/.."
# Keep build-machine paths (home directory, checkout location) out of the
# binary: panic messages embed source file paths.
cargo_home=${CARGO_HOME:-$HOME/.cargo}
remap="--remap-path-prefix=$cargo_home/registry/src=/cargo/registry/src --remap-path-prefix=$cargo_home/git/checkouts=/cargo/git --remap-path-prefix=$(pwd)=/cardconnect"
env "CC_$lvar=$llvm/clang" \
    "CARGO_TARGET_${tvar}_RUSTFLAGS=$remap" \
    "CFLAGS_$lvar=--target=$ctarget -ffreestanding" \
    "AR_$lvar=$llvm/llvm-ar" \
    "CARGO_TARGET_${tvar}_LINKER=rust-lld" \
    cargo build --release --target "$target"
echo "built target/$target/release/cardconnect"
