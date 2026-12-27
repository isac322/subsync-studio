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
    -comp zstd -Xcompression-level 6 "$@"
  sudo chown "$USER" "$images/$name.sqfs"
  ls -lh "$images/$name.sqfs"
}

case $1 in
  mount) # profile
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
    run bash .github/ci/linux.sh provision
    ;;
  provision) # inside the root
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
    ;;
  run)
    shift
    run "$@"
    ;;
  save-base)
    snapshot base "$root" -e deps
    ;;
  save-deps) # profile
    # Only dependencies are kept, never artifacts of this package.
    run cargo clean --package "$(run cargo pkgid | tr -d '\r')" --profile "$2"
    snapshot "$2" "$root/deps"
    ;;
  *)
    echo "Unknown command: $1" >&2
    exit 2
    ;;
esac
