#!/usr/bin/env bash
# Build the image and start busfactor-rs serve with compose.yaml, in the
# foreground: Ctrl+C stops and removes it. With -d, start it in the
# background instead and stop it with ./stop.sh.
#
#   ./start.sh            # build and start in the foreground
#   ./start.sh -d         # build and start in the background
set -euo pipefail
cd "$(dirname "$0")"

# compose.yaml reads .env; create it from the example on the first run.
if [[ ! -f .env ]]; then
    cp .env.example .env
    echo "Created .env from .env.example; edit it to change the settings."
fi

# Where the page is reachable: the same settings and defaults as compose.yaml.
setting() {
    local value
    value=$(sed -n "s/^$1=//p" .env | tail -n 1)
    echo "${value:-$2}"
}
url="http://$(setting BUSFACTOR_HOST_ADDRESS 127.0.0.1):$(setting BUSFACTOR_HOST_PORT 8080)/"

# A container left over from an earlier run would be started again instead
# of one from the freshly built image: remove it first.
podman-compose down > /dev/null 2>&1 || true

if [[ "${1:-}" == "-d" || "${1:-}" == "--detach" ]]; then
    podman-compose up --build -d
    echo "Started; open $url"
    echo "Logs: podman-compose logs -f    Stop: ./stop.sh"
    exit
fi

# Ctrl+C only stops the container; remove it, too, as ./stop.sh would.
trap 'echo "Removing the container..."; podman-compose down > /dev/null 2>&1 || true' EXIT
echo "Starting; open $url (Ctrl+C stops)"
podman-compose up --build
