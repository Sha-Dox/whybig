#!/bin/sh
# Builds every platform and puts the programs where the npm package expects them.
# Needs a Mac, and the four targets below added with rustup.
set -e
cd "$(dirname "$0")/.."

export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
cargo build --release \
  --target aarch64-apple-darwin --target x86_64-apple-darwin \
  --target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl

out=npm/native
rm -rf $out
mkdir -p $out/macos $out/linux-x64 $out/linux-arm64
lipo -create target/aarch64-apple-darwin/release/whybig target/x86_64-apple-darwin/release/whybig \
  -output $out/macos/whybig
codesign -f -s - $out/macos/whybig
cp target/x86_64-unknown-linux-musl/release/whybig $out/linux-x64/
cp target/aarch64-unknown-linux-musl/release/whybig $out/linux-arm64/
