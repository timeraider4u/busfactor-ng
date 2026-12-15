#!/usr/bin/env bash
# Stop and remove the container of ./start.sh -d; after a foreground
# ./start.sh only needed in case Ctrl+C left one behind. The clones
# in ./clones (BUSFACTOR_HOST_CLONES) are kept.
set -euo pipefail
cd "$(dirname "$0")"

podman-compose down
