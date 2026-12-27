#!/usr/bin/env python3
"""Print the cache key of every snapshot as GitHub step outputs.

Keys follow what the compiled dependencies depend on. The version of the app
itself is left out, so a release does not discard them.
"""
import hashlib
import json
import tomllib
from pathlib import Path


def digest(*parts):
    data = json.dumps(parts, sort_keys=True, default=str).encode()
    return hashlib.sha256(data).hexdigest()[:16]


def files(*patterns):
    return [
        (str(path), path.read_text())
        for pattern in patterns
        for path in sorted(Path().glob(pattern))
    ]


manifest = tomllib.loads(Path("Cargo.toml").read_text())
manifest["package"] = {"edition": manifest["package"].get("edition")}
lock = tomllib.loads(Path("Cargo.lock").read_text())
external = [package for package in lock["package"] if "source" in package]

crates = digest(manifest, external)
rust = digest(files("rust-toolchain.toml"))
system = digest(files(".github/ci/packages.txt", ".github/ci/linux.sh"))
flake = digest(files("flake.lock", "flake.nix", "nix/*.nix", ".github/ci/nix.sh"))

print(f"base=base-{system}-{rust}")
print(f"base_near=base-{system}-")
for profile in ("dev", "release"):
    print(f"{profile}={profile}-{rust}-{system}-{crates}")
    print(f"{profile}_near={profile}-{rust}-{system}-")
    print(f"{profile}_far={profile}-{rust}-")
print(f"nix=nix-{rust}-{flake}-{crates}")
print(f"nix_near=nix-{rust}-{flake}-")
print(f"nix_far=nix-{rust}-")
