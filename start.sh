#!/usr/bin/env bash
# Build the image and start busfactor-rs serve with compose.yaml, in the
# background. Stop it again with ./stop.sh.
#
#   ./start.sh            # build and start in the background
#   ./start.sh --fg       # build and start in the foreground (Ctrl+C stops)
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

if [[ "${1:-}" == "--fg" || "${1:-}" == "-f" ]]; then
    echo "Starting in the foreground; open $url"
    exec podman-compose up --build
fi

podman-compose up --build -d
echo "Started; open $url"
echo "Logs: podman-compose logs -f    Stop: ./stop.sh"
