#!/usr/bin/env bash
# Checks the page of `busfactor-rs serve` in headless Firefox: the page steps
# through every mode and metric with its own controls (`#check`), has the
# server recompute each, and logs the bus factor and the number of files it
# shows. Both must equal what `compute` writes.
#
#   scripts/serve-check.sh HISTORY_FILE [ANALYSIS]
#
# ANALYSIS, a JSON object such as {"source": "file:///x.git", "ref":
# "origin/main", "depth": 500}, names the repository HISTORY_FILE was
# exported from. The page of a second server, started without a history,
# then enters it in its form twice: the server must read it, show the same
# numbers, and answer the second time from its cache.
#
# BUSFACTOR_FIREFOX names the browser binary [default: firefox].
# BUSFACTOR_SERVE names a command that runs the server instead of the native
# binary (scripts/container-check.sh runs it in a container): it gets the
# arguments of `serve`, must print "Serving at <URL>" on stdout with the URL
# the browser can reach, and stop on SIGTERM.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
history=${1:?usage: scripts/serve-check.sh HISTORY_FILE [ANALYSIS]}
analysis=${2:-}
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

# Percent-encodes $1 byte by byte for a URL fragment.
uri() {
  local LC_ALL=C s=$1 out="" c i
  for ((i = 0; i < ${#s}; i++)); do
    c=${s:i:1}
    case $c in
      [a-zA-Z0-9._~/:-]) out+=$c ;;
      *) printf -v c '%%%02X' "'$c"; out+=$c ;;
    esac
  done
  printf '%s' "$out"
}

for mode in legacy fixed; do
  for metric in last_change multiple_changes distinct_changes weighted_distinct_changes; do
    out="$work/$mode-$metric"
    "$bin" --quiet --mode "$mode" compute --history "$history" --metric "${metric//_/-}" -o "$out"
    printf '%s %s factor=%d files=%d\n' "$mode" "$metric" \
      "$(count '"status": "in bus factor"' "$out/user_relevance.json")" \
      "$(count '"type": "file"' "$out/files.json")"
  done
done | sort > "$work/expected"

# Starts serve with the given arguments, opens its page at `#check<hash>` in
# headless Firefox and leaves what the page logged in $work/page.
check_page() {
  local hash=$1 out=$work/serve-$RANDOM
  shift
  mkdir "$out"
  if [[ -n "${BUSFACTOR_SERVE:-}" ]]; then
    "$BUSFACTOR_SERVE" "$@" > "$out/serve.out" &
  else
    "$bin" --quiet serve --no-open --port 0 "$@" > "$out/serve.out" &
  fi
  local server=$!
  pids+=("$server")
  local url=""
  for _ in $(seq 100); do
    url=$(sed -n 's/^Serving at \(http:[^ ]*\)$/\1/p' "$out/serve.out")
    [[ -n "$url" ]] && break
    sleep 0.1
  done
  if [[ -z "$url" ]]; then
    echo "serve-check: the server printed no URL" >&2
    exit 1
  fi

  mkdir "$out/profile"
  cat > "$out/profile/user.js" <<'EOF2'
user_pref("devtools.console.stdout.content", true);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
EOF2
  "$firefox" --headless --no-remote --profile "$out/profile" "${url}#check${hash}" \
    > "$out/firefox.log" 2>&1 &
  local browser=$!
  pids+=("$browser")

  local started=$SECONDS
  until grep -qE 'busfactor-rs check: (done|error)' "$out/firefox.log"; do
    if (( SECONDS - started > timeout )); then
      echo "serve-check: no result from the page after $timeout s" >&2
      exit 1
    fi
    sleep 0.2
  done
  kill "$browser" "$server" 2>/dev/null || true

  sed -n 's/.*busfactor-rs check: \(.*[^"]\)"\{0,1\}$/\1/p' "$out/firefox.log" > "$work/page"
  if grep -q '^error' "$work/page"; then
    echo "serve-check: the page failed:" >&2
    grep '^error' "$work/page" >&2
    exit 1
  fi
}

# Compares what the page showed with what compute wrote.
compare() {
  grep -v -e '^done$' -e '^analyzed ' "$work/page" | sort > "$work/shown"
  if ! diff -u "$work/expected" "$work/shown"; then
    echo "serve-check: the page shows other numbers than compute (- compute, + page)" >&2
    exit 1
  fi
}

check_page "" --history "$history"
compare
printf 'The page of serve shows the native numbers:\n'
sed 's/^/  /' "$work/shown"

if [[ -n "$analysis" ]]; then
  check_page "=$(uri "$analysis")"
  compare
  printf 'analyzed cached=false\nanalyzed cached=true\n' > "$work/expected-analyzed"
  if ! diff -u "$work/expected-analyzed" <(grep '^analyzed ' "$work/page"); then
    echo "serve-check: the page's analysis was not read once, then taken from the cache" >&2
    exit 1
  fi
  printf 'The page analyzed %s itself with the same numbers, the second time from the cache.\n' \
    "$analysis"
fi
