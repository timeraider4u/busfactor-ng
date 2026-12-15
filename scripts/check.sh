#!/usr/bin/env bash
# Local checks for the busfactor-rs workspace. Run before every commit.
# Stops at the first failing step.
#
# The parity tests compare against the git-ignored baselines in
# old-busfactor-podman/ and skip those that are missing; the skips are
# reported at the end. BUSFACTOR_REQUIRE_BASELINES=1 makes them fail instead.
#
# The wasm package is built first, so that busfactor-rs embeds the current
# one for `serve`. The last steps run it in headless Firefox and compare with
# native results: the bare core on this repository's own history, then the
# page of `serve` on pytest at depth 500 (this repository when the pytest
# mirror of scripts/baseline-repos.sh is missing), loaded once as a history
# file and once entered in the page's form. They are skipped, and
# reported, when wasm-bindgen-cli or Firefox is missing.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
export RUSTFLAGS="-D warnings"

step() { printf '\n==> %s\n' "$*"; }

step "fmt"
cargo fmt --all --check
step "wasm package"
wasm_skipped=""
status=0
scripts/build-wasm.sh || status=$?
if [[ $status -eq 2 ]]; then
  wasm_skipped="wasm-bindgen-cli missing, see the message above"
elif [[ $status -ne 0 ]]; then
  exit $status
fi
step "clippy"
cargo clippy --workspace --all-targets --locked
step "test"
skipped_reports="${CARGO_TARGET_DIR:-target}/tmp/parity-skipped-*.txt"
rm -f $skipped_reports
cargo test --workspace --locked
step "wasm32 build of busfactor-rs-core"
cargo build -p busfactor-rs-core --target wasm32-unknown-unknown --locked

step "wasm in Firefox gives the native numbers"
target="${CARGO_TARGET_DIR:-target}"
if [[ -z "$wasm_skipped" ]] && ! command -v "${BUSFACTOR_FIREFOX:-firefox}" >/dev/null; then
  wasm_skipped="Firefox not found (BUSFACTOR_FIREFOX names another binary)"
fi
if [[ -z "$wasm_skipped" ]]; then
  mkdir -p "$target/tmp"
  cargo run -q -p busfactor-rs-cli --locked -- --quiet export \
    --history "$target/tmp/check-history.json.gz" .
  cargo run -q -p busfactor-rs-wasm --example browser-check --locked -- \
    "$target/wasm/pkg" "$target/tmp/check-history.json.gz"

  step "the page of serve shows the native numbers"
  serve_history="$target/tmp/check-history.json.gz"
  serve_analysis="{\"source\": \"$(realpath .)\"}"
  pytest=old-busfactor-podman/repos/pytest.git
  if [[ -d "$pytest" ]]; then
    serve_history="$target/tmp/check-serve-history.json.gz"
    pytest_url="file://$(realpath "$pytest")"
    cargo run -q -p busfactor-rs-cli --locked -- --quiet export \
      --history "$serve_history" --ref origin/9.2.x --depth 500 "$pytest_url"
    serve_analysis="{\"source\": \"$pytest_url\", \"ref\": \"origin/9.2.x\", \"depth\": 500}"
  fi
  scripts/serve-check.sh "$serve_history" "$serve_analysis"
fi

# shellcheck disable=SC2086 # the glob is meant to expand
skipped=$(cat $skipped_reports 2>/dev/null || true)
if [[ -n "$skipped" || -n "$wasm_skipped" ]]; then
  printf '\nAll checks passed, but some were skipped.\n'
fi
if [[ -n "$skipped" ]]; then
  printf '\nParity baselines skipped\n'
  printf '(see old-busfactor-podman/ and scripts/baseline-repos.sh):\n'
  printf '  %s\n' "${skipped//$'\n'/$'\n'  }"
  printf 'Only the committed fixture was compared for these.\n'
fi
if [[ -n "$wasm_skipped" ]]; then
  printf '\nwasm and serve in Firefox skipped: %s\n' "$wasm_skipped"
fi
if [[ -z "$skipped" && -z "$wasm_skipped" ]]; then
  printf '\nAll checks passed.\n'
fi
