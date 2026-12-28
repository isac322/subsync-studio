#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
recipe=packaging/$1 # aur or aur-bin
remote=$2
if [[ -n $(git status --porcelain --untracked-files=all -- "$recipe") ]]; then
    echo 'Commit the AUR recipe before publishing.' >&2
    exit 1
fi
commit=$(git subtree split --prefix="$recipe" HEAD)
expected=$'100644 blob .SRCINFO\n100644 blob PKGBUILD'
actual=$(git ls-tree -r --format='%(objectmode) %(objecttype) %(path)' "$commit")
if [[ $actual != "$expected" ]]; then
    echo 'Only PKGBUILD and .SRCINFO may be published.' >&2
    exit 1
fi
# A plain push rejects divergent AUR history instead of overwriting it.
git push "$remote" "$commit:refs/heads/master"
head=$(git ls-remote --exit-code "$remote" refs/heads/master | cut -f1)
[[ $head == "$commit" ]]
