#!/usr/bin/env bash
# Install what is missing for building, inside the root of linux.sh.
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
mapfile -t packages < .github/ci/packages.txt
if ! dpkg-query --show "${packages[@]}" >/dev/null 2>&1; then
  apt-get update -qq
  apt-get install -qq --yes --no-install-recommends \
    -o Dpkg::Options::=--force-unsafe-io "${packages[@]}" >/dev/null
  apt-get clean
  # Build scripts watch library folders. Installing packages again must not
  # make compiled crates look outdated.
  find /usr/lib /usr/include -newer /etc/os-release \
    -exec touch --no-dereference --reference=/etc/os-release {} +
fi
if ! command -v rustup >/dev/null; then
  curl -fsSL --retry 3 --proto '=https' https://sh.rustup.rs |
    CARGO_HOME=/opt/rustup sh -s -- -y --no-modify-path --default-toolchain none
fi
rustup toolchain install --no-self-update
rustc --version
