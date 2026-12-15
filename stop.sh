#!/usr/bin/env bash
# Stop and remove the container that ./start.sh started. The clones in
# ./clones (BUSFACTOR_HOST_CLONES) are kept.
set -euo pipefail
cd "$(dirname "$0")"

podman-compose down
