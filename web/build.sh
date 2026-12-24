#!/bin/sh
# Build the demo into web/dist/index.html, a single self-contained file.
# Needs the wasm32-unknown-unknown target, wasm-bindgen-cli at the version
# pinned in crates/wasm/Cargo.toml, and Node.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
cd "$root"
cargo build --release -p howunique-wasm --target wasm32-unknown-unknown
rm -rf "$here/.bindgen"
wasm-bindgen --target no-modules --no-typescript --out-dir "$here/.bindgen" \
  target/wasm32-unknown-unknown/release/howunique_wasm.wasm
node "$here/build.mjs"
rm -rf "$here/.bindgen"
