#!/usr/bin/env bash
# Local checks for the busfactor-rs workspace. Run before every commit.
# Stops at the first failing step.
#
# The parity tests compare against the git-ignored baselines in
# old-busfactor-podman/ and skip those that are missing; the skips are
# reported at the end. BUSFACTOR_REQUIRE_BASELINES=1 makes them fail instead.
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
skipped_reports="${CARGO_TARGET_DIR:-target}/tmp/parity-skipped-*.txt"
rm -f $skipped_reports
cargo test --workspace --locked
step "wasm32 build of busfactor-rs-core"
cargo build -p busfactor-rs-core --target wasm32-unknown-unknown --locked

# shellcheck disable=SC2086 # the glob is meant to expand
skipped=$(cat $skipped_reports 2>/dev/null || true)
if [[ -n "$skipped" ]]; then
  printf '\nAll checks passed, but parity baselines were skipped\n'
  printf '(see old-busfactor-podman/ and scripts/baseline-repos.sh):\n'
  printf '  %s\n' "${skipped//$'\n'/$'\n'  }"
  printf 'Only the committed fixture was compared for these.\n'
else
  printf '\nAll checks passed.\n'
fi
