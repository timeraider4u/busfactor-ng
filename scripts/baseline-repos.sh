#!/usr/bin/env bash
# Makes bare mirrors of the repositories behind the baseline runs in
# old-busfactor-podman/output, in the git-ignored old-busfactor-podman/repos/:
# the analyzed branch at the commit_sha of repo_data.meta.json, without tags
# outside its history. Cloning a mirror as the old podman setup cloned the
# original (--single-branch --branch B --depth D) gives the baseline's
# repository. The parity tests (crates/busfactor-rs-cli/tests/parity.rs) do
# that when a mirror is present.
#
# Usage: scripts/baseline-repos.sh [NAME...]   (default: busfactor pytest)
#   NAME is busfactor, pytest or django; django is several hundred MB.
set -euo pipefail

cd "$(dirname "$0")/.."
dest=old-busfactor-podman/repos
mkdir -p "$dest"

# mirror NAME URL BRANCH SHA
mirror() {
    local name=$1 url=$2 branch=$3 sha=$4
    local repo="$dest/$name.git"
    printf '==> %s: %s at %s\n' "$name" "$branch" "${sha:0:10}"
    rm -rf "$repo" "$repo.tmp"
    git clone --quiet --bare --single-branch --branch "$branch" "$url" "$repo.tmp"
    git -C "$repo.tmp" update-ref "refs/heads/$branch" "$sha"
    git -C "$repo.tmp" for-each-ref --format='%(refname:short)' refs/tags |
        while read -r tag; do
            git -C "$repo.tmp" merge-base --is-ancestor "$tag" "$sha" ||
                git -C "$repo.tmp" tag --delete "$tag" >/dev/null
        done
    git -C "$repo.tmp" symbolic-ref HEAD "refs/heads/$branch"
    mv "$repo.tmp" "$repo"
}

for name in "${@:-busfactor pytest}"; do
    for n in $name; do
        case $n in
        busfactor) mirror busfactor https://github.com/SOM-Research/busfactor.git master \
            dd83df584dac523b259a5b897724dc78df01037a ;;
        pytest) mirror pytest https://github.com/pytest-dev/pytest.git 9.2.x \
            953362ae9a9a249e0d6e695a20fb996172105fc6 ;;
        django) mirror django https://github.com/django/django.git stable/5.2.x \
            33d2e5948a0bd365d1f41901bf7e44ec25ec6101 ;;
        *) echo "unknown baseline repository: $n" >&2; exit 2 ;;
        esac
    done
done
