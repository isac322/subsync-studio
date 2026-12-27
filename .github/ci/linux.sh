#!/usr/bin/env bash
# Run commands in an Ubuntu root that is stored as compressed snapshots.
# A snapshot is mounted instead of unpacked. Writes go to an overlay, so apt,
# rustup and Cargo only have to add what the snapshot does not have yet.
set -euo pipefail

state=$HOME/linux
images=$HOME/snapshots
root=$state/root

overlay() { # image, mount point
  local name
  name=$(basename "$1" .sqfs)
  sudo mkdir -p "$2" "$state/$name/"{lower,upper,work}
  sudo mount -t squashfs -o loop,ro "$1" "$state/$name/lower"
  sudo mount -t overlay overlay \
    -o "lowerdir=$state/$name/lower,upperdir=$state/$name/upper,workdir=$state/$name/work" "$2"
}

run() {
  sudo podman run --rm --network host --security-opt label=disable \
    --volume "$PWD:$PWD" --workdir "$PWD" \
    --env CARGO_HOME=/deps/cargo --env CARGO_TARGET_DIR=/deps/target \
    --env CARGO_INCREMENTAL=0 --env CARGO_TERM_COLOR=always \
    --env RUSTUP_HOME=/opt/rustup --env HOME=/root --env LANG=C.UTF-8 \
    --env PATH=/opt/rustup/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    --env BINARY --env NFPM \
    --rootfs "$root" "$@"
}

snapshot() { # name, directory, mksquashfs options
  local name=$1 directory=$2
  shift 2
  mkdir -p "$images"
  sudo mksquashfs "$directory" "$images/$name.sqfs" -noappend -quiet -no-progress \
    -comp zstd -Xcompression-level 12 "$@"
  sudo chown "$USER" "$images/$name.sqfs"
  ls -lh "$images/$name.sqfs"
}

case $1 in
  mount) # name of the dependencies
    if [[ -f $images/base.sqfs ]]; then
      overlay "$images/base.sqfs" "$root"
    else
      mkdir -p "$root"
      container=$(sudo podman create docker.io/library/ubuntu:24.04)
      sudo podman export "$container" | sudo tar -C "$root" -xf -
      sudo podman rm "$container" >/dev/null
    fi
    if [[ -f $images/$2.sqfs ]]; then
      overlay "$images/$2.sqfs" "$root/deps"
    fi
    ;;
  provision)
    run bash .github/ci/install.sh
    ;;
  run)
    shift
    run "$@"
    ;;
  save-base)
    snapshot base "$root" -e deps
    ;;
  save-deps) # name
    # Only dependencies are kept, never artifacts of this package.
    run cargo clean --package "$(run cargo pkgid | tr -d '\r')" --profile "${2/check/dev}"
    snapshot "$2" "$root/deps"
    ;;
  *)
    echo "Unknown command: $1" >&2
    exit 2
    ;;
esac
