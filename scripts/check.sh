#!/usr/bin/env bash
# Local checks for the busfactor-rs workspace. Run before every commit.
# Stops at the first failing step.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export RUSTFLAGS="-D warnings"

step() { printf '\n==> %s\n' "$*"; }

step "fmt"
cargo fmt --all --check
step "clippy"
cargo clippy --workspace --all-targets --locked
step "test"
cargo test --workspace --locked
step "wasm32 build of busfactor-rs-core"
cargo build -p busfactor-rs-core --target wasm32-unknown-unknown --locked

printf '\nAll checks passed.\n'
