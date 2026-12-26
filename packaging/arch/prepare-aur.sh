#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

if [[ $# != 2 || ! $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    printf 'Usage: %s VERSION NEW_OUTPUT_DIRECTORY\n' "$0" >&2
    exit 2
fi

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
output=$(realpath -m -- "$2")
if [[ $output == "$repo" || $output == "$repo/"* ]]; then
    printf 'Choose an output directory outside the source checkout.\n' >&2
    exit 2
fi
if [[ -e $output || -L $output ]]; then
    printf 'Output already exists: %s\n' "$output" >&2
    exit 2
fi

version=$1
name=subsync-studio-$version
url=https://github.com/isac322/subsync-studio/archive/v$version.tar.gz
work=$(mktemp -d -- "$(dirname -- "$output")/.subsync-aur.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
archive=$work/$name.tar.gz

curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --output "$archive" "$url"
read -r checksum _ < <(sha256sum < "$archive")

mkdir -- "$work/submission"
(
    cd -- "$work/submission"
    bsdtar -xOf "$archive" "$name/packaging/arch/PKGBUILD.in" > PKGBUILD
    printf "\nsha256sums=('%s')\n" "$checksum" >> PKGBUILD
    makepkg --printsrcinfo > .SRCINFO
    if ! grep -Fxq $'\tsource = '"$name.tar.gz::$url" .SRCINFO; then
        printf 'The tagged recipe does not match the source URL: %s\n' "$url" >&2
        exit 1
    fi
)
mv -T -- "$work/submission" "$output"
