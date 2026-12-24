#!/usr/bin/env bash
# rmcpをcrates.ioから取得し、wasm32で動かすためのパッチを当てて vendor/rmcp に置く。
set -euo pipefail
cd "$(dirname "$0")"

version=3.17.0
sha256=7c873a454021a27fbfcb2f04c63f8d1fae9998d3f0b3eff277795ed78794ffcf
stamp="$version $(sha256sum rmcp-wasm32.patch | cut -d' ' -f1)"
[ "$(cat vendor/rmcp/.stamp 2>/dev/null)" = "$stamp" ] && exit 0

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "https://static.crates.io/crates/rmcp/rmcp-$version.crate" -o "$tmp/rmcp.crate"
echo "$sha256  $tmp/rmcp.crate" | sha256sum -c - >/dev/null
rm -rf vendor/rmcp
mkdir -p vendor/rmcp
tar -xzf "$tmp/rmcp.crate" -C vendor/rmcp --strip-components=1
patch -s -d vendor/rmcp -p1 <rmcp-wasm32.patch
echo "$stamp" >vendor/rmcp/.stamp
