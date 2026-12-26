#!/usr/bin/env bash
set -euo pipefail

# Keep the GitHub archive immutable. Only update the recipe on main after tagging.
cd "$(dirname "$0")/../packaging/aur"
version=${1#v}
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo 'Expected a release such as v0.1.1' >&2
    exit 1
fi
old=$(sed -n 's/^pkgver=//p' PKGBUILD)
if (( $(vercmp "$version" "$old") < 0 )); then
    echo 'Refusing to downgrade the AUR package.' >&2
    exit 1
fi
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
archive="subsync-studio-$version.tar.gz"
url="https://github.com/isac322/subsync-studio/archive/v$version.tar.gz"
curl -fsSL --retry 3 --proto '=https' --proto-redir '=https' -o "$work/$archive" "$url"
read -r hash _ < <(sha256sum "$work/$archive")
if [[ $version == "$old" ]]; then
    grep -Fxq "sha256sums=('$hash')" PKGBUILD || { echo 'The same release now has a different checksum.' >&2; exit 1; }
    cp PKGBUILD "$work/"
else
    sed -e "s/^pkgver=.*/pkgver=$version/" -e 's/^pkgrel=.*/pkgrel=1/' \
        -e "s/^sha256sums=.*/sha256sums=('$hash')/" PKGBUILD > "$work/PKGBUILD"
fi
(
    cd "$work"
    makepkg --printsrcinfo > .SRCINFO
    grep -Fxq $'\tsource = '"$archive::$url" .SRCINFO
    grep -Fxq $'\tsha256sums = '"$hash" .SRCINFO
    makepkg --verifysource
    namcap PKGBUILD
)
install -m644 "$work/PKGBUILD" "$work/.SRCINFO" .
