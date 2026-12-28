#!/usr/bin/env bash
set -euo pipefail
# Keep the GitHub archive immutable. Only update the recipes on main after tagging.
cd "$(dirname "$0")/../packaging"
version=${1#v}
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo 'Expected a release such as v0.1.1' >&2
  exit 1
fi

update() ( # recipe folder
  cd "$1"
  old=$(sed -n 's/^pkgver=//p' PKGBUILD)
  if (( $(vercmp "$version" "$old") < 0 )); then
    echo 'Refusing to downgrade the AUR package.' >&2
    exit 1
  fi
  work=$(mktemp -d)
  trap 'rm -rf -- "$work"' EXIT
  if [[ $version == "$old" ]]; then
    cp PKGBUILD "$work/"
  else
    sed -e "s/^pkgver=.*/pkgver=$version/" -e 's/^pkgrel=.*/pkgrel=1/' PKGBUILD > "$work/PKGBUILD"
  fi
  # shellcheck disable=SC1091,SC2154
  source=$(. "$work/PKGBUILD" && printf '%s' "${source[0]}")
  archive=${source%%::*}
  archive=${archive##*/}
  curl -fsSL --retry 3 --proto '=https' --proto-redir '=https' -o "$work/$archive" "${source#*::}"
  read -r hash _ < <(sha256sum "$work/$archive")
  if [[ $version == "$old" ]]; then
    grep -Fxq "sha256sums=('$hash')" PKGBUILD || { echo 'The same release now has a different checksum.' >&2; exit 1; }
  else
    sed -i "s/^sha256sums=.*/sha256sums=('$hash')/" "$work/PKGBUILD"
  fi
  (
    cd "$work"
    makepkg --printsrcinfo > .SRCINFO
    grep -Fxq $'\tsource = '"$source" .SRCINFO
    grep -Fxq $'\tsha256sums = '"$hash" .SRCINFO
    makepkg --verifysource
    namcap PKGBUILD
  )
  install -m644 "$work/PKGBUILD" "$work/.SRCINFO" .
)

update aur
update aur-bin
