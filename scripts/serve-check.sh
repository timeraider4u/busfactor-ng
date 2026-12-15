#!/usr/bin/env bash
# Checks the page of `busfactor-rs serve` in headless Firefox: the page loads
# the history from the server, steps through every mode and metric with its
# own controls (`#check`), and logs the bus factor and the number of files it
# shows. Both must equal what `compute` writes natively.
#
#   scripts/serve-check.sh HISTORY_FILE
#
# Needs the WebAssembly package (scripts/build-wasm.sh) before the build.
# BUSFACTOR_FIREFOX names the browser binary [default: firefox].
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
history=${1:?usage: scripts/serve-check.sh HISTORY_FILE}
target="${CARGO_TARGET_DIR:-target}"
firefox="${BUSFACTOR_FIREFOX:-firefox}"
timeout=120

cargo build -q -p busfactor-rs-cli --locked
bin="$target/debug/busfactor-rs"
mkdir -p "$target/tmp"
work=$(mktemp -d "$target/tmp/serve-check.XXXXXX")
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf -- "${work:?}"
}
trap cleanup EXIT

count() { grep -o "$1" "$2" | wc -l; }

for mode in legacy fixed; do
  for metric in last_change multiple_changes distinct_changes weighted_distinct_changes; do
    out="$work/$mode-$metric"
    "$bin" --quiet --mode "$mode" compute --history "$history" --metric "${metric//_/-}" -o "$out"
    printf '%s %s factor=%d files=%d\n' "$mode" "$metric" \
      "$(count '"status": "in bus factor"' "$out/user_relevance.json")" \
      "$(count '"type": "file"' "$out/files.json")"
  done
done | sort > "$work/expected"

"$bin" --quiet serve --no-open --port 0 --history "$history" > "$work/serve.out" &
pids+=($!)
url=""
for _ in $(seq 100); do
  url=$(sed -n 's/^Serving at \(http:[^ ]*\)$/\1/p' "$work/serve.out")
  [[ -n "$url" ]] && break
  sleep 0.1
done
if [[ -z "$url" ]]; then
  echo "serve-check: the server printed no URL" >&2
  exit 1
fi

mkdir "$work/profile"
cat > "$work/profile/user.js" <<'EOF'
user_pref("devtools.console.stdout.content", true);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
EOF
"$firefox" --headless --no-remote --profile "$work/profile" "${url}#check" \
  > "$work/firefox.log" 2>&1 &
pids+=($!)

started=$SECONDS
until grep -qE 'busfactor-rs check: (done|error)' "$work/firefox.log"; do
  if (( SECONDS - started > timeout )); then
    echo "serve-check: no result from the page after $timeout s" >&2
    exit 1
  fi
  sleep 0.2
done

sed -n 's/.*busfactor-rs check: \(.*[^"]\)"\{0,1\}$/\1/p' "$work/firefox.log" > "$work/page"
if grep -q '^error' "$work/page"; then
  echo "serve-check: the page failed:" >&2
  grep '^error' "$work/page" >&2
  exit 1
fi
grep -v '^done$' "$work/page" | sort > "$work/shown"
if ! diff -u "$work/expected" "$work/shown"; then
  echo "serve-check: the page shows other numbers than compute (- compute, + page)" >&2
  exit 1
fi
printf 'The page of serve shows the native numbers:\n'
sed 's/^/  /' "$work/shown"
