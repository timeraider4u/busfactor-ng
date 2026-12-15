#!/usr/bin/env bash
# Builds busfactor-rs-wasm into an ES module for the browser (--target web,
# no bundler): target/wasm/pkg/busfactor_rs_wasm.js and _bg.wasm.
#
# Needs wasm-bindgen-cli at the version of the wasm-bindgen crate in
# Cargo.lock; prints the install command otherwise and exits with 2.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

want=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')
have=$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2 || true)
if [[ "$have" != "$want" ]]; then
  printf 'wasm-bindgen %s is needed (found: %s). Install it with:\n' "$want" "${have:-none}" >&2
  printf '  cargo install --locked wasm-bindgen-cli --version %s\n' "$want" >&2
  exit 2
fi

target="${CARGO_TARGET_DIR:-target}"
cargo build -p busfactor-rs-wasm --target wasm32-unknown-unknown --release --locked
rm -rf "$target/wasm/pkg"
wasm-bindgen --target web --no-typescript --out-dir "$target/wasm/pkg" \
  "$target/wasm32-unknown-unknown/release/busfactor_rs_wasm.wasm"
