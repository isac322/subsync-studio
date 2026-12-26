#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# CI: with Go >= 1.27.4 and binutils, install the pinned nFPM tool with:
#   go install github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.49.2
# Add Go's bin directory to PATH or set NFPM to the installed executable.
set -eu
cd "$(dirname "$0")/.."

export LC_ALL=C
nfpm=${NFPM:-nfpm}
if ! command -v "$nfpm" >/dev/null; then
    printf '%s\n' 'nFPM not found. Install it with: go install github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.49.2' >&2
    exit 1
fi

BINARY=${BINARY:-target/release/subsync-studio}
if [ ! -f "$BINARY" ] || [ ! -x "$BINARY" ]; then
    printf 'Release executable not found: %s (build it or set BINARY)\n' "$BINARY" >&2
    exit 1
fi
BINARY=$(realpath -- "$BINARY")
elf_header=$(readelf --file-header --wide "$BINARY")
if ! printf '%s\n' "$elf_header" | grep -q 'Class:.*ELF64' ||
    ! printf '%s\n' "$elf_header" | grep -q 'Machine:.*Advanced Micro Devices X86-64'; then
    printf 'Expected an x86-64 ELF executable: %s\n' "$BINARY" >&2
    exit 1
fi

# Keep the dependency floor tied to the release executable, not the package host.
elf_versions=$(readelf --version-info --wide "$BINARY")
GLIBC_MIN=$(printf '%s\n' "$elf_versions" |
    awk '$2 == "Name:" && $3 ~ /^GLIBC_[0-9.]+$/ && $5 == "none" { print substr($3, 7) }' |
    sort -V | tail -n 1)
if [ -z "$GLIBC_MIN" ]; then
    printf 'Expected a dynamically linked glibc executable: %s\n' "$BINARY" >&2
    exit 1
fi

PACKAGE_VERSION=$(awk '
    /^\[package\]/ { package_section = 1; next }
    /^\[/ { package_section = 0 }
    package_section && /^[[:space:]]*version[[:space:]]*=/ {
        split($0, fields, "\"")
        print fields[2]
        exit
    }
' Cargo.toml)
if [ -z "$PACKAGE_VERSION" ]; then
    printf '%s\n' 'Missing [package] version in Cargo.toml.' >&2
    exit 1
fi
export BINARY GLIBC_MIN PACKAGE_VERSION

mkdir -p dist
work=$(mktemp -d dist/.packages.XXXXXX)
trap 'rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM
artifact=subsync-studio-$PACKAGE_VERSION-x86_64
for format in deb rpm; do
    "$nfpm" package --config packaging/nfpm.yaml --packager "$format" --target "$work/$artifact.$format"
done
mv -- "$work/$artifact.deb" "$work/$artifact.rpm" dist/
printf 'Built dist/%s.deb and dist/%s.rpm\n' "$artifact" "$artifact"
