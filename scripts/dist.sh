#!/usr/bin/env bash
# Build the release files into dist/ and check what they contain.
set -euo pipefail
cd "$(dirname "$0")/.."

profile=${1:-release}
target=${CARGO_TARGET_DIR:-target}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cargo build --locked --profile "$profile"
# Cargo keeps the dev profile in a folder named debug.
strip -o "$work/subsync-studio" "$target/${profile/#dev/debug}/subsync-studio"
export BINARY=$work/subsync-studio

DESTDIR=$work/stage scripts/install.sh
"$work/stage/usr/bin/subsync-studio" --version
version=$(python3 -c 'import tomllib;print(tomllib.load(open("Cargo.toml","rb"))["package"]["version"])')
rm -rf dist
mkdir dist
tar -C "$work/stage" -czf "dist/subsync-studio-$version-x86_64.tar.gz" usr

curl -fsSL --retry 3 https://github.com/goreleaser/nfpm/releases/download/v2.49.2/nfpm_2.49.2_Linux_x86_64.tar.gz -o "$work/nfpm.tar.gz"
echo "494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15  $work/nfpm.tar.gz" | sha256sum -c -
tar -xf "$work/nfpm.tar.gz" -C "$work" nfpm
NFPM=$work/nfpm scripts/packages.sh
dpkg-deb -x dist/*.deb "$work/deb"
cmp "$BINARY" "$work/deb/usr/bin/subsync-studio"
rpm -qpl dist/*.rpm | grep -Fx /usr/bin/subsync-studio
(cd dist && sha256sum -- *.deb *.rpm *.tar.gz > SHA256SUMS)
