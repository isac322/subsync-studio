#!/usr/bin/env bash
# Move to the versions that Dependabot is about to propose.
set -euo pipefail

stable=$(curl -fsSL --retry 3 https://static.rust-lang.org/dist/channel-rust-stable.toml |
  python3 -c 'import sys, tomllib; print(tomllib.load(sys.stdin.buffer)["pkg"]["rust"]["version"].split()[0])')
sed -i "s/^channel = .*/channel = \"$stable\"/" rust-toolchain.toml
# Same waiting time for new releases as in dependabot.yml. Cargo refuses when
# the lock file already has a younger version, and then nothing changes.
CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE='3 days' cargo update || echo 'Dependencies stay as they are.'
if command -v nix >/dev/null; then
  nix flake update
fi
git diff --stat
