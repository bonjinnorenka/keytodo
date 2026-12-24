#!/usr/bin/env bash
# keytodo-ffi の iOS 向けビルド一式。
# cargo build (device + simulator) → uniffi-bindgen でSwift生成 → xcframework 作成。
set -euo pipefail
cd "$(dirname "$0")/.."

# rustupプロキシ(~/.cargo/bin)が壊れている環境向けに、iOSターゲットを持つ
# ツールチェーンのcargoを直接使う。見つからなければPATH上のcargoにフォールバック。
CARGO=""
for toolchain in "$HOME"/.rustup/toolchains/*/; do
  if [ -d "$toolchain/lib/rustlib/aarch64-apple-ios" ] && [ -x "$toolchain/bin/cargo" ]; then
    CARGO="$toolchain/bin/cargo"
    break
  fi
done
CARGO="${CARGO:-cargo}"

BINDGEN=""
for candidate in "$HOME/.cargo/bin/uniffi-bindgen" "$(command -v uniffi-bindgen || true)"; do
  if [ -n "$candidate" ] && [ -x "$candidate" ]; then
    BINDGEN="$candidate"
    break
  fi
done
BINDGEN="${BINDGEN:-uniffi-bindgen}"

echo "cargo: $CARGO"
echo "uniffi-bindgen: $BINDGEN"

"$CARGO" build --release --manifest-path ffi/Cargo.toml --target aarch64-apple-ios
"$CARGO" build --release --manifest-path ffi/Cargo.toml --target aarch64-apple-ios-sim

"$BINDGEN" generate \
  --library ffi/target/aarch64-apple-ios/release/libkeytodo_ffi.a \
  --language swift \
  --out-dir Generated

# 出力先が残っていると失敗するため、生成物なので消してから作り直す。
rm -rf KeyTodoFFI.xcframework
xcodebuild -create-xcframework \
  -library ffi/target/aarch64-apple-ios/release/libkeytodo_ffi.a -headers Generated \
  -library ffi/target/aarch64-apple-ios-sim/release/libkeytodo_ffi.a -headers Generated \
  -output KeyTodoFFI.xcframework

echo "Done: KeyTodoFFI.xcframework / Generated/keytodo.swift"
