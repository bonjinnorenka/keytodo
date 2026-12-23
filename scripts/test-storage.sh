#!/usr/bin/env bash
# Garage(S3互換ストレージ)をDockerで起動し、統合テストを実行する。
set -euo pipefail
cd "$(dirname "$0")/.."

image=dxflrs/garage:v2.3.0
port="${KEYTODO_TEST_PORT:-3900}"
name="keytodo-test-garage-$$"

config="$(mktemp)"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -f "$config"' EXIT
chmod 644 "$config"
cat >"$config" <<TOML
metadata_dir = "/tmp/meta"
data_dir = "/tmp/data"
db_engine = "sqlite"
replication_factor = 1
rpc_bind_addr = "127.0.0.1:3901"
rpc_secret = "$(openssl rand -hex 32)"

[s3_api]
s3_region = "garage"
api_bind_addr = "0.0.0.0:3900"
root_domain = ".s3.keytodo.test"
TOML

export KEYTODO_TEST_S3_ENDPOINT="http://127.0.0.1:$port"
export KEYTODO_TEST_S3_VIRTUAL_ENDPOINT="http://s3.keytodo.test"
export KEYTODO_TEST_S3_REGION=garage
export KEYTODO_TEST_S3_BUCKET=keytodo-test
KEYTODO_TEST_S3_ACCESS_KEY_ID="GK$(openssl rand -hex 12)"
KEYTODO_TEST_S3_SECRET_ACCESS_KEY="$(openssl rand -hex 32)"
export KEYTODO_TEST_S3_ACCESS_KEY_ID KEYTODO_TEST_S3_SECRET_ACCESS_KEY

docker run -d --name "$name" -p "127.0.0.1:$port:3900" \
  -v "$config:/etc/garage.toml:ro" \
  -e GARAGE_DEFAULT_ACCESS_KEY="$KEYTODO_TEST_S3_ACCESS_KEY_ID" \
  -e GARAGE_DEFAULT_SECRET_KEY="$KEYTODO_TEST_S3_SECRET_ACCESS_KEY" \
  -e GARAGE_DEFAULT_BUCKET="$KEYTODO_TEST_S3_BUCKET" \
  "$image" /garage server --single-node --default-bucket >/dev/null

for attempt in $(seq 1 60); do
  if docker exec "$name" /garage bucket info "$KEYTODO_TEST_S3_BUCKET" >/dev/null 2>&1; then
    break
  fi
  if [ "$attempt" = 60 ] || [ -z "$(docker ps -q --filter "name=$name")" ]; then
    docker logs "$name"
    exit 1
  fi
  sleep 0.5
done

cargo test --workspace -- --ignored --skip virtual_hosted
# <bucket>.s3.keytodo.test はDNSで解決できないため、Garage自身をHTTPプロキシとして指定して届ける。
env -u no_proxy -u NO_PROXY http_proxy="http://127.0.0.1:$port" \
  cargo test -p keytodo-core --test storage -- --ignored virtual_hosted
