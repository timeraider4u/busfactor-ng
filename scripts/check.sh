#!/usr/bin/env bash
# Local checks for the busfactor-rs workspace. Run before every commit.
# Stops at the first failing step.
#
# The parity tests compare against the git-ignored baselines in
# baselines/ and skip those that are missing; the skips are
# reported at the end. BUSFACTOR_REQUIRE_BASELINES=1 makes them fail instead.
#
# busfactor-rs-core is also built for wasm32-unknown-unknown, which keeps it
# free of native dependencies. The last step opens the page of `serve` in
# headless Firefox and compares what it shows with `compute`: pytest at depth
# 500 (this repository when the pytest mirror of scripts/baseline-repos.sh is
# missing), loaded once as a history file and once entered in the page's
# form. It is skipped, and reported, when Firefox is missing.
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

step "the page of serve shows the native numbers"
target="${CARGO_TARGET_DIR:-target}"
browser_skipped=""
if ! command -v "${BUSFACTOR_FIREFOX:-firefox}" >/dev/null; then
  browser_skipped="Firefox not found (BUSFACTOR_FIREFOX names another binary)"
fi
if [[ -z "$browser_skipped" ]]; then
  mkdir -p "$target/tmp"
  serve_history="$target/tmp/check-serve-history.json.gz"
  pytest=baselines/repos/pytest.git
  if [[ -d "$pytest" ]]; then
    pytest_url="file://$(realpath "$pytest")"
    cargo run -q -p busfactor-rs-cli --locked -- --quiet export \
      --history "$serve_history" --ref origin/9.2.x --depth 500 "$pytest_url"
    serve_analysis="{\"source\": \"$pytest_url\", \"ref\": \"origin/9.2.x\", \"depth\": 500}"
  else
    cargo run -q -p busfactor-rs-cli --locked -- --quiet export --history "$serve_history" .
    serve_analysis="{\"source\": \"$(realpath .)\"}"
  fi
  scripts/serve-check.sh "$serve_history" "$serve_analysis"
fi

# shellcheck disable=SC2086 # the glob is meant to expand
skipped=$(cat $skipped_reports 2>/dev/null || true)
if [[ -n "$skipped" || -n "$browser_skipped" ]]; then
  printf '\nAll checks passed, but some were skipped.\n'
fi
if [[ -n "$skipped" ]]; then
  printf '\nParity baselines skipped\n'
  printf '(see baselines/ and scripts/baseline-repos.sh):\n'
  printf '  %s\n' "${skipped//$'\n'/$'\n'  }"
  printf 'Only the committed fixture was compared for these.\n'
fi
if [[ -n "$browser_skipped" ]]; then
  printf '\nThe page of serve in Firefox skipped: %s\n' "$browser_skipped"
fi
if [[ -z "$skipped" && -z "$browser_skipped" ]]; then
  printf '\nAll checks passed.\n'
fi
