#!/usr/bin/env bash
# Checks the container image (Containerfile) against the native binary:
#
# 1. builds the image busfactor-rs;
# 2. analyzes this repository in the container, in both modes, and compares
#    every output file with what the native binary writes;
# 3. runs scripts/serve-check.sh against serve in the container, published on
#    a free host port other than 8080: the page must show the native numbers,
#    also for this repository entered in its form, and the container must
#    print http://127.0.0.1:8080/ with its hint and stop cleanly on SIGTERM.
#
#   scripts/container-check.sh
#
# BUSFACTOR_CONTAINER names the engine [default: podman; docker works too].
# BUSFACTOR_FIREFOX is passed on to serve-check.sh.
#
# For serve, the container sees this repository read-only at its own path
# and works in it, so the paths that serve-check.sh passes mean the same
# inside. A local
# repository is given as a path: the image has no git, which cloning a
# file:// URL would need.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
engine="${BUSFACTOR_CONTAINER:-podman}"
image=busfactor-rs
target="${CARGO_TARGET_DIR:-target}"
repo=$(realpath .)
name=$(basename "$repo") # the project name in the output

step() { printf '\n==> %s\n' "$*"; }

# Runs the container as the calling user, as the README does: it can then
# read and write the mounted folders, and owns what it writes. Rootless
# podman also needs keep-id, or it maps that user to another host id.
as_me=(--user "$(id -u):$(id -g)")
if "$engine" --version | grep -qi podman; then
  as_me+=(--userns=keep-id)
fi

step "build the image"
"$engine" build -q -t "$image" . > /dev/null

cargo build -q -p busfactor-rs-cli --locked
bin="$target/debug/busfactor-rs"
mkdir -p "$target/tmp"
work=$(realpath "$(mktemp -d "$target/tmp/container-check.XXXXXX")")
trap 'rm -rf -- "${work:?}"' EXIT

step "analyze in the container writes what the native binary writes"
for mode in legacy fixed; do
  mkdir "$work/native-$mode" "$work/container-$mode"
  "$bin" --quiet --mode "$mode" analyze -o "$work/native-$mode" .
  # As the README runs it: the image's own working directory and HOME.
  "$engine" run --rm "${as_me[@]}" -v "$repo:/repo/$name:ro" \
    -v "$work/container-$mode:/out" \
    "$image" --quiet --mode "$mode" analyze -o /out "/repo/$name"
  if ! diff -r "$work/native-$mode" "$work/container-$mode"; then
    echo "container-check: $mode: the container writes other files (< native, > container)" >&2
    exit 1
  fi
  printf '%s: %s files, all identical\n' "$mode" "$(find "$work/native-$mode" -type f | wc -l)"
done

step "the page of serve in the container shows the native numbers"
if ! command -v "${BUSFACTOR_FIREFOX:-firefox}" >/dev/null; then
  echo "container-check: Firefox not found (BUSFACTOR_FIREFOX names another binary)" >&2
  exit 1
fi
history="$work/history.json.gz"
"$bin" --quiet export --history "$history" .

# serve in the container for serve-check.sh: published on a free host port,
# it prints that port's URL, and SIGTERM stops the container. Each start
# appends the container's exit code to $work/exits.
cat > "$work/serve" <<EOF
#!/usr/bin/env bash
set -euo pipefail
engine=$(printf %q "$engine")
as_me=($(printf '%q ' "${as_me[@]}"))
work=$(printf %q "$work")
name=busfactor-rs-check-\$\$
"\$engine" run -d --name "\$name" "\${as_me[@]}" -p 127.0.0.1::8080 -v $(printf %q "$repo:$repo:ro") \\
  -w $(printf %q "$repo") $(printf %q "$image") serve "\$@" > /dev/null
stopped=""
stop() {
  [[ -z "\$stopped" ]] || return 0
  stopped=1
  trap '' TERM INT # a second SIGTERM must not cut this short
  "\$engine" stop -t 10 "\$name" > /dev/null 2>&1 || true
  "\$engine" wait "\$name" >> "\$work/exits" 2>/dev/null || echo "no exit code" >> "\$work/exits"
  "\$engine" logs "\$name" > "\$work/\$name.log" 2>&1 || true
  "\$engine" rm -f "\$name" > /dev/null 2>&1 || true
}
trap stop EXIT
trap 'exit 0' TERM INT
for _ in \$(seq 100); do
  "\$engine" logs "\$name" 2>&1 | grep -q '^Serving at' && break
  if [[ "\$("\$engine" inspect -f '{{.State.Running}}' "\$name")" != true ]]; then
    echo "container-check: serve in the container stopped:" >&2
    "\$engine" logs "\$name" >&2
    exit 1
  fi
  sleep 0.1
done
"\$engine" logs "\$name" > "\$work/\$name.start" 2>&1
host=\$("\$engine" port "\$name" 8080 | head -n 1)
if [[ "\${host##*:}" == 8080 ]]; then
  echo "container-check: published on host port 8080; the check needs another one" >&2
  exit 1
fi
echo "Serving at http://\$host/"
"\$engine" wait "\$name" > /dev/null &
wait \$! || true
EOF
chmod +x "$work/serve"

BUSFACTOR_SERVE="$work/serve" scripts/serve-check.sh "$history" "{\"source\": \"$repo\"}"

for start in "$work"/*.start; do
  for line in "Serving at http://127.0.0.1:8080/" \
    "In a container, open the host port that port 8080 is published on"; do
    if ! grep -qF "$line" "$start"; then
      echo "container-check: the container did not print: $line" >&2
      sed 's/^/  /' "$start" >&2
      exit 1
    fi
  done
done
starts=$(find "$work" -name '*.start' | wc -l)
if [[ "$(sort -u "$work/exits")" != 0 || "$(wc -l < "$work/exits")" -ne "$starts" ]]; then
  echo "container-check: serve in the container did not stop cleanly on SIGTERM; exit codes:" >&2
  sed 's/^/  /' "$work/exits" >&2
  exit 1
fi
printf 'The container printed http://127.0.0.1:8080/ and its hint, and stopped on SIGTERM (%d starts).\n' \
  "$starts"
printf '\nThe container check passed.\n'
