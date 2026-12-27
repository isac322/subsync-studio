#!/usr/bin/env bash
# Use Nix from a mounted snapshot of /nix, which also holds compiled crates.
set -euo pipefail

state=$HOME/nix-snapshot
image=$HOME/snapshots/nix.sqfs
target=/nix/var/ci/target

run() {
  sudo env HOME=/root XDG_CACHE_HOME=/nix/var/ci/cache \
    NIX_CONFIG="experimental-features = nix-command flakes
sandbox = true
build-users-group =
max-jobs = 16
http-connections = 128
max-substitution-jobs = 128
extra-sandbox-paths = /build/cargo-target=$target
flake-registry =
warn-dirty = false" \
    /nix/var/nix/profiles/default/bin/nix "$@"
}

case $1 in
  mount)
    sudo mkdir -p /nix "$state/"{lower,upper,work}
    sudo mount -t squashfs -o loop,ro "$image" "$state/lower"
    sudo mount -t overlay overlay \
      -o "lowerdir=$state/lower,upperdir=$state/upper,workdir=$state/work" /nix
    ;;
  run)
    shift
    sudo mkdir -p "$target"
    run "$@"
    ;;
  save)
    # The daemon of the installer must not write while the store is read.
    sudo systemctl stop 'nix-daemon*' 'determinate-nixd*' 2>/dev/null || true
    # Only dependencies are kept, never artifacts of this package.
    sudo find "$target" -depth -name 'subsync?studio*' -exec rm -rf {} +
    run build --out-link /nix/var/ci/inputs "path:$PWD#checks.x86_64-linux.default.inputDerivation"
    run store gc
    # Evaluating fetches the flake inputs again, this time into the snapshot.
    run eval --raw "path:$PWD#checks.x86_64-linux.default.drvPath"
    sudo du -xsm /nix/store/* | sort -rn | head -25; sudo du -xsm /nix/var/*
    mkdir -p "$(dirname "$image")"
    sudo mksquashfs /nix "$image" -noappend -quiet -no-progress -comp zstd -Xcompression-level 12
    sudo chown "$USER" "$image"
    ls -lh "$image"
    ;;
  *)
    echo "Unknown command: $1" >&2
    exit 2
    ;;
esac
