# KeyTodo

S3互換オブジェクトストレージだけをデータベースとして使うTodo管理システムです。外部データベースや常駐バックエンドは不要で、特定のクラウド事業者にも依存しません。

| クレート | 役割 |
| --- | --- |
| [`keytodo-core`](crates/keytodo-core) | Todo操作、データモデル、バリデーション、S3通信を行う非同期ライブラリ |
| [`keytodo-mcp`](crates/keytodo-mcp) | [RunBridge](https://github.com/bonjinnorenka/runbridge)上で動作するMCP Server |

## MCP Serverの起動

```bash
export KEYTODO_S3_ENDPOINT=https://s3.example.com
export KEYTODO_S3_REGION=auto
export KEYTODO_S3_BUCKET=my-bucket
export KEYTODO_S3_ACCESS_KEY_ID=...
export KEYTODO_S3_SECRET_ACCESS_KEY=...
export KEYTODO_TIMEZONE=Asia/Tokyo
cargo run --release -p keytodo-mcp
```

MCPのエンドポイントは `http://localhost:8080/mcp` です。Streamable HTTPをセッションなしで提供し、MCP 2026-07-28とそれ以前のバージョンの両方に対応します。MCPの処理は[自前の小さな実装](crates/keytodo-mcp/src/protocol.rs)で、セッション、サーバーからの通知、ストリーミングには対応しません。`GET /health` はプロセスの生存確認用で、ストレージには接続しません。

> [!WARNING]
> `KEYTODO_MCP_TOKEN` を設定しない場合、認証はありません。インターネットに公開するときはトークンを設定するか、Cloudflare Access等の認証の内側に置いてください(Workers版はどちらの指定もないと動きません)。

### 設定

| 環境変数 | 既定値 | 説明 |
| --- | --- | --- |
| `KEYTODO_S3_ENDPOINT` | 必須 | `https://host[:port][/path]` |
| `KEYTODO_S3_REGION` | 必須 | 署名に使うリージョン |
| `KEYTODO_S3_BUCKET` | 必須 | |
| `KEYTODO_S3_ACCESS_KEY_ID` | 必須 | |
| `KEYTODO_S3_SECRET_ACCESS_KEY` | 必須 | |
| `KEYTODO_S3_SESSION_TOKEN` | なし | 一時的な認証情報を使う場合 |
| `KEYTODO_ROOT_PREFIX` | `keytodo` | この下に `v1/active/` と `v1/archive/` を置く。空文字列ならバケット直下 |
| `KEYTODO_S3_ADDRESSING_STYLE` | `path` | `path` または `virtual` |
| `KEYTODO_S3_COPY_MODE` | `auto` | `auto`: COPY非対応ならGET・PUTで代替、`native`: COPYのみ、`get-put`: 常にGET・PUT |
| `KEYTODO_S3_TIMEOUT_SECONDS` | `30` | 1リクエストあたり |
| `KEYTODO_TIMEZONE` | `UTC` | 日付のみの期限(23:59)やオフセットなしの日時を解釈するIANAタイムゾーン |
| `KEYTODO_MCP_TOKEN` | なし | 設定すると `/mcp` に `Authorization: Bearer <token>` を要求する。空白を含まない32文字以上のASCII(`openssl rand -hex 32` で生成)。空文字列はエラー |
| `KEYTODO_MCP_ALLOW_UNAUTHENTICATED` | `false` | Workers版をトークンなしで動かす場合に `true`。すべてのリクエストを別の仕組みで認証するときだけ使う |
| `KEYTODO_MCP_HOST` | `127.0.0.1` | 待ち受けアドレス。コンテナでは `0.0.0.0` |
| `PORT` | `8080` | |
| `KEYTODO_MCP_ALLOWED_HOSTS` | `localhost,127.0.0.1,::1` | 受け付けるHostヘッダー(カンマ区切り)。別のホスト名で公開する場合に設定する。`*` は検証しない |
| `KEYTODO_MCP_ALLOWED_ORIGINS` | なし | 受け付けるOriginヘッダー(カンマ区切り)。未設定ならOrigin付きのリクエストをすべて拒否する |

`KEYTODO_MCP_HOST` と `PORT` はHTTPサーバーとして動かす場合のみ有効です。LambdaやCGIで動かすには、RunBridgeのfeatureを切り替えてビルドします。

```bash
cargo build --release -p keytodo-mcp --no-default-features --features lambda
```

Apacheで動かすCGIは、`CGIPassAuth On` を指定しないと `Authorization` ヘッダーが渡されません。

### Cloudflare Workers(実験的)

[`crates/keytodo-worker`](crates/keytodo-worker) は、同じMCP Serverを `wasm32-unknown-unknown` でビルドしてWorkersで動かします。

```bash
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.9.0 --locked
cd crates/keytodo-worker
# .dev.vars に下の「Workersの変数とSecret」を書く
npx wrangler@4 dev
KEYTODO_MCP_TOKEN=... node verify/smoke.mjs http://localhost:8787  # 別のターミナルで実行
```

#### Workersの変数とSecret

個人の値はリポジトリに置きません。ローカルでは `.dev.vars`、本番ではダッシュボードのWorkerの「Settings > Variables and Secrets」で設定します。

| 名前 | 種類 | R2を使う場合の値 |
| --- | --- | --- |
| `KEYTODO_S3_ENDPOINT` | Text | `https://<ACCOUNT_ID>.r2.cloudflarestorage.com` |
| `KEYTODO_S3_REGION` | Text | `auto` |
| `KEYTODO_S3_BUCKET` | Text | バケット名 |
| `KEYTODO_S3_ACCESS_KEY_ID` | Secret | R2のAPIトークン(対象バケットのObject Read & Write)のアクセスキーID |
| `KEYTODO_S3_SECRET_ACCESS_KEY` | Secret | 同じくシークレットアクセスキー |
| `KEYTODO_MCP_TOKEN` | Secret | `openssl rand -hex 32` の出力 |
| `KEYTODO_MCP_ALLOWED_HOSTS` | Text | 公開するホスト名(例: `keytodo.<subdomain>.workers.dev`) |
| `KEYTODO_TIMEZONE` | Text | 任意(例: `Asia/Tokyo`) |

#### Workers Buildsでのデプロイ

1. R2のバケットとAPIトークンを作ります。
2. Workers & PagesでリポジトリをWorker名 `keytodo` として接続し、次のように設定します。
   - Root directory: `crates/keytodo-worker`
   - Build command: 空
   - Deploy command: 下の1行(ビルドイメージの一覧にRustがないため、ここで導入します)
3. デプロイ後に、上の変数とSecretを設定します。設定が揃うまでは、リクエストはエラーになります。

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --target wasm32-unknown-unknown && . "$HOME/.cargo/env" && cargo install worker-build --version 0.9.0 --locked && npx wrangler@4 deploy
```

MCPクライアントには `https://<ホスト名>/mcp` と `Authorization: Bearer <token>` ヘッダーを設定します。ヘッダーを指定できないクライアントから使う場合は、トークンの代わりにCloudflare AccessのManaged OAuthで保護し、`KEYTODO_MCP_ALLOW_UNAUTHENTICATED=true` を指定します。この構成では、Worker単位のAccess(workers.devと独自ドメインの両方が対象)で保護してください。

> [!CAUTION]
> ホスト名単位のAccessで独自ドメインだけを保護する場合は、`wrangler.toml` を `workers_dev = false` に変更してください。ダッシュボードでworkers.devを無効にしても、次のデプロイで再び有効になります。

ネイティブ版との違いと制約は次の通りです。

- 接続が切れても処理は `waitUntil` で継続しますが、Workersが打ち切るまでの猶予は約30秒です。
- ローカルのworkerdでのみ確認しています。実環境へのデプロイとCPU時間の計測はしていません。

### Tool

`list_tasks`、`get_task`、`create_task`、`update_task`、`complete_task`、`reopen_task`、`delete_task`

`update_task` は省略した項目を変更しません。期限、カテゴリ、説明は空文字列、タグは空配列で未設定に戻せます。

### 認証の追加

`keytodo_mcp::router` はRunBridgeの `Router` を返すため、OAuthやCloudflare Accessの検証は `RunBridge::builder().middleware(...)` で外側に追加できます。

## データ形式

1タスクを1オブジェクトとし、一覧に必要な情報はすべてObject Keyに格納します。本文は説明のUTF-8テキストです。

```text
<root>/v1/active/<id>.<rev>.<nonce>.<size>.<due>.<name>.<category>.<tags>
<root>/v1/archive/<id>.<rev>.<nonce>.<size>.<due>.<name>.<category>.<tags>
```

- `id` はULID、`due` はUTCの `20261224T145900Z` 形式です。
- `rev`(8桁)、`nonce`(16桁)、`size`(8桁)は固定長の16進数で、更新のたびに増える版、同時書き込みを区別する乱数、本文のbyte数です。
- `name`、`category`、各タグはpaddingなしのBase64URLです。タグは `~` で区切り、未設定の項目は `~` とします。
- `<id>` 以降は255 bytesごとに `/` で区切ります。ファイル名の上限が255 bytesのストレージ(MinIO等)でも保存するためです。読み取るときは `/` を取り除いてから解釈します。
- タスク名は100 bytes以下、キー全体は1024 bytes以下です。`archive` は `active` より1 byte長いため、常に `archive` 側の長さで検証します。

## 整合性

ロックは行わず、Last Write Winsとします。

- 書き込みは、説明だけの更新も含めて毎回新しいキーに行い、成功を確認してから古いキーを削除します。キーは再利用しないため、複数の端末が同時に操作しても、最新の版が削除されることはありません。
- 削除に失敗すると `partial_success` を返します。同じ操作を再実行すると復旧します。
- 同じIDのオブジェクトが複数ある場合は、`rev` が最も大きいものを採用します。同じ版から同時に更新された場合は、LastModifiedが新しい方を採用します。
- 本文の長さが `size` と一致しないオブジェクトは、書き込みが不完全なものとして無視します。
- 有効なタスクだけの一覧は `active/` しか参照しません。完了の途中で削除に失敗したタスクは、再実行するまでこの一覧に残ります。
- `create_task` は呼び出しごとに新しいIDを採番するため、再実行すると重複します。

## ストレージの要件

PUT、GET、DELETE、ListObjectsV2、AWS Signature Version 4に対応している必要があります。COPYは任意です。LISTには書き込みと削除が直ちに反映される必要があります(強い整合性)。

## 開発

```bash
cargo test --workspace
```

実際のS3互換ストレージに対する統合テストは、Dockerで[Garage](https://garagehq.deuxfleurs.fr/)を起動して実行します。

```bash
./scripts/test-storage.sh
```
