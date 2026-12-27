#!/usr/bin/env bash
# Move to the versions that Dependabot is about to propose.
set -euo pipefail

stable=$(curl -fsSL --retry 3 https://static.rust-lang.org/dist/channel-rust-stable.toml |
  python3 -c 'import sys, tomllib; print(tomllib.load(sys.stdin.buffer)["pkg"]["rust"]["version"].split()[0])')
sed -i "s/^channel = .*/channel = \"$stable\"/" rust-toolchain.toml
RUSTUP_TOOLCHAIN=stable cargo update
if command -v nix >/dev/null; then
  nix flake update
fi
git diff --stat
