#!/usr/bin/env bash
# Builds the Rust library for the app: app/src/main/jniLibs/<abi>/.
# Needs ANDROID_NDK_HOME (or ANDROID_NDK_LATEST_HOME, as on GitHub's runners)
# and `rustup target add aarch64-linux-android x86_64-linux-android`.
set -euo pipefail
cd "$(dirname "$0")"
ndk="${ANDROID_NDK_HOME:-${ANDROID_NDK_LATEST_HOME:?set ANDROID_NDK_HOME to the Android NDK}}"
toolchain="${RUST_TOOLCHAIN:-1.98.1}"
bin=$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)
suffix=""
if [ -f "$bin/aarch64-linux-android30-clang.cmd" ]; then suffix=".cmd"; fi
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android30-clang$suffix"
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$bin/x86_64-linux-android30-clang$suffix"
build() {
  # Android 15 devices may use 16 KB pages.
  rustup run "$toolchain" cargo rustc --locked --release --manifest-path ../Cargo.toml -p freefall-mobile \
    --lib --crate-type cdylib --target "$1" -- -C link-arg=-Wl,-z,max-page-size=16384 -C strip=symbols
  mkdir -p "app/src/main/jniLibs/$2"
  cp "../target/$1/release/libfreefall_mobile.so" "app/src/main/jniLibs/$2/"
}
build aarch64-linux-android arm64-v8a
build x86_64-linux-android x86_64
