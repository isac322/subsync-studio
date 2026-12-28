#!/usr/bin/env bash
set -euo pipefail
# Write the recipes of a release into checkouts of the AUR packages.
# Versions and checksums only exist there, so publishing never commits to main.
version=${1#v}
checkouts=$(realpath "$2")
recipes=$(realpath "$(dirname "$0")/../packaging")
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo 'Expected a release such as v0.1.1' >&2
  exit 1
fi

update() ( # package, recipe folder
  cd "$checkouts/$1"
  old=$(sed -n 's/^pkgver=//p' PKGBUILD)
  release=$(sed -n 's/^pkgrel=//p' PKGBUILD)
  if (( $(vercmp "$version" "$old") < 0 )); then
    echo 'Refusing to downgrade the AUR package.' >&2
    exit 1
  fi
  [[ $version == "$old" ]] || release=1
  work=$(mktemp -d)
  trap 'rm -rf -- "$work"' EXIT
  sed -e "s/^pkgver=.*/pkgver=$version/" -e "s/^pkgrel=.*/pkgrel=$release/" "$recipes/$2/PKGBUILD" > "$work/PKGBUILD"
  # shellcheck disable=SC1091,SC2154
  source=$(. "$work/PKGBUILD" && printf '%s' "${source[0]}")
  archive=${source%%::*}
  archive=${archive##*/}
  curl -fsSL --retry 3 --proto '=https' --proto-redir '=https' -o "$work/$archive" "${source#*::}"
  read -r hash _ < <(sha256sum "$work/$archive")
  if [[ $version == "$old" ]] && ! grep -Fxq "sha256sums=('$hash')" PKGBUILD; then
    echo 'The same release now has a different checksum.' >&2
    exit 1
  fi
  sed -i "s/^sha256sums=.*/sha256sums=('$hash')/" "$work/PKGBUILD"
  if [[ $version == "$old" ]] && ! cmp -s PKGBUILD "$work/PKGBUILD"; then
    sed -i "s/^pkgrel=.*/pkgrel=$((release + 1))/" "$work/PKGBUILD"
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

update subsync-studio aur
update subsync-studio-bin aur-bin
