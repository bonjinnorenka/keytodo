# KeyTodo iOSアプリ

SwiftUIアプリ。`keytodo-core`(Rust)をUniFFI経由で静的リンクし、S3互換
ストレージ(Cloudflare R2等)のタスクデータを直接読み書きする。
サーバー・OAuth・Associated Domainsは使わない。

## 構成

- `ffi/` — `keytodo-core`(パス依存 `../../../crates/keytodo-core`)を包むUniFFI crate。`KeyTodoClient`を公開
- `Generated/` — `uniffi-bindgen`が生成する `keytodo.swift` / `keytodoFFI.h` / modulemap
- `KeyTodoFFI.xcframework` — device/simulator両対応の静的ライブラリ(生成物)
- `KeyTodo/` — SwiftUIアプリ本体
- `project.yml` — XcodeGen定義

## ビルド

```sh
# FFI (cargo build → Swiftバインディング → xcframework)。初回・ffi変更時のみ
./scripts/build-ffi.sh

# Xcodeプロジェクト生成 (project.yml 変更時)
xcodegen generate

# シミュレータビルド
xcodebuild -project KeyTodo.xcodeproj -scheme KeyTodo \
  -destination 'platform=iOS Simulator,name=iPhone 17' build
```

## 注意点

- `~/.cargo/bin/cargo` は壊れたsymlink。cargoは
  `~/.rustup/toolchains/stable-aarch64-apple-darwin/bin/cargo` を使う
  (iOSターゲットはstable側にのみインストール済み)。`scripts/build-ffi.sh` が自動検出する
- `uniffi-bindgen` は `~/.cargo/bin/uniffi-bindgen`(実バイナリ)を使う
- 生成Swiftは `#if canImport(keytodoFFI)` で分岐するため、アプリ側は
  `KeyTodo/KeyTodo-Bridging-Header.h` + `HEADER_SEARCH_PATHS=$(SRCROOT)/Generated`
  でC APIを取り込む(xcframeworkのHeadersはclang moduleとして公開されない)
- 接続設定(S3互換: endpoint/region/bucket/キー類/アドレッシング/コピー方式/
  タイムゾーン)はKeychainに `WhenUnlockedThisDeviceOnly` で保存。R2の場合
  regionは `auto`、time_zoneは `Asia/Tokyo` を明示する
- coreの `Partial` エラー(書き込み成功・後片付け残り)は `CoreTaskRepository`
  が同じ操作を最大2回再実行する。`Transport` は適用不明なので `create` は
  自動再試行しない(重複するため)
- `Storage` エラーの `code`/`message` はログに出さない(statusのみ保持)
- coreに無いカテゴリ・タグ絞り込みと件数制限はアプリ側(`TaskListViewModel`/
  `CoreTaskRepository`)で行う
