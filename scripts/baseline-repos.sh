#!/usr/bin/env bash
# Recreates the git repositories behind the baseline runs in
# old-busfactor-podman/output, as the old podman setup cloned them, into the
# git-ignored old-busfactor-podman/repos/. The extraction parity test
# (crates/busfactor-rs-cli/tests/parity.rs) uses them when present.
#
# Usage: scripts/baseline-repos.sh [--with-django]
#   django needs a full clone of one branch first (several hundred MB).
set -euo pipefail

cd "$(dirname "$0")/.."
dest=old-busfactor-podman/repos
mkdir -p "$dest"

# clone_at NAME URL BRANCH SHA DEPTH
# Clones BRANCH as `git clone --single-branch --branch BRANCH --depth DEPTH`
# did, but with BRANCH at SHA (the commit_sha of repo_data.meta.json) and
# without tags that are not in SHA's history.
clone_at() {
    local name=$1 url=$2 branch=$3 sha=$4 depth=$5
    local full="$dest/.$name-full"
    printf '==> %s at %s\n' "$name" "${sha:0:10}"
    rm -rf "$dest/$name" "$full"
    git clone --quiet --single-branch --branch "$branch" "$url" "$full"
    git -C "$full" update-ref "refs/heads/$branch" "$sha"
    git -C "$full" for-each-ref --format='%(refname:short)' refs/tags |
        while read -r tag; do
            git -C "$full" merge-base --is-ancestor "$tag" "$sha" ||
                git -C "$full" tag --delete "$tag" >/dev/null
        done
    git clone --quiet --single-branch --branch "$branch" \
        ${depth:+--depth "$depth"} "file://$PWD/$full" "$dest/$name"
    rm -rf "$full"
}

clone_at busfactor https://github.com/SOM-Research/busfactor.git master \
    dd83df584dac523b259a5b897724dc78df01037a ""
clone_at pytest https://github.com/pytest-dev/pytest.git 9.2.x \
    953362ae9a9a249e0d6e695a20fb996172105fc6 500
if [[ ${1:-} == --with-django ]]; then
    clone_at django https://github.com/django/django.git stable/5.2.x \
        33d2e5948a0bd365d1f41901bf7e44ec25ec6101 500
fi
