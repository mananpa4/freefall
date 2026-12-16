#!/usr/bin/env bash
# Builds the Rust library for the platform Xcode asks for. Run by the target's
# first build phase; needs `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:$PATH"
case "${PLATFORM_NAME:-iphonesimulator}" in
  iphoneos) target=aarch64-apple-ios ;;
  iphonesimulator) target=aarch64-apple-ios-sim ;;
  *) echo "not an iOS build: $PLATFORM_NAME" >&2; exit 1 ;;
esac
# Cargo also builds for the Mac (build scripts): Xcode's SDKROOT would break that.
unset SDKROOT
rustup run "${RUST_TOOLCHAIN:-1.98.1}" cargo rustc --locked --release --manifest-path ../Cargo.toml -p freefall-mobile \
  --lib --crate-type staticlib --target "$target"
mkdir -p "build/native-${PLATFORM_NAME:-iphonesimulator}"
cp "../target/$target/release/libfreefall_mobile.a" "build/native-${PLATFORM_NAME:-iphonesimulator}/"
