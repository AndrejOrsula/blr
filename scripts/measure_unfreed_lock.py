#!/usr/bin/env python3
"""Prepare the isolated MEM-01 probe lock from the maintained workspace lock."""

from __future__ import annotations

import argparse
import subprocess
import sys
import tomllib
from pathlib import Path


def registry_packages(lock_path: Path) -> dict[tuple[str, str, str], str]:
    try:
        data = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise ValueError(f"cannot read lockfile {lock_path}: {error}") from error

    packages: dict[tuple[str, str, str], str] = {}
    for package in data.get("package", []):
        source = package.get("source", "")
        if not source.startswith("registry+"):
            continue
        identity = (package["name"], package["version"], source)
        if identity in packages:
            raise ValueError(f"duplicate registry package in {lock_path}: {identity}")
        checksum = package.get("checksum")
        if not checksum:
            raise ValueError(
                f"registry package lacks checksum in {lock_path}: {identity}"
            )
        packages[identity] = checksum
    return packages


def prepare(root_lock: Path, manifest: Path) -> None:
    probe_lock = manifest.parent / "Cargo.lock"
    try:
        root_contents = root_lock.read_bytes()
        with probe_lock.open("xb") as destination:
            destination.write(root_contents)
    except OSError as error:
        raise ValueError(f"cannot seed probe lock from {root_lock}: {error}") from error

    command = [
        "cargo",
        "metadata",
        "--offline",
        "--format-version",
        "1",
        "--manifest-path",
        str(manifest),
    ]
    print("MEM-01 probe metadata command: " + " ".join(command), flush=True)
    result = subprocess.run(command, check=False, stdout=subprocess.DEVNULL)
    if result.returncode:
        raise CargoCommandError(result.returncode)

    root_packages = registry_packages(root_lock)
    probe_packages = registry_packages(probe_lock)
    drift = [
        (identity, checksum, root_packages.get(identity))
        for identity, checksum in probe_packages.items()
        if root_packages.get(identity) != checksum
    ]
    if drift:
        details = "; ".join(
            f"{identity[0]} {identity[1]}: probe checksum {actual}, root checksum {expected}"
            for identity, actual, expected in drift
        )
        raise ValueError(f"probe registry lock differs from root lock: {details}")

    print(
        "MEM-01 probe registry lock verified: "
        f"{len(probe_packages)} registry packages match root lock",
        flush=True,
    )
    print(
        "MEM-01 non-registry lock entries are outside this registry checksum comparison",
        flush=True,
    )


def build(manifest: Path) -> None:
    command = [
        "cargo",
        "build",
        "--locked",
        "--offline",
        "--manifest-path",
        str(manifest),
    ]
    print("MEM-01 probe build command: " + " ".join(command), flush=True)
    result = subprocess.run(command, check=False)
    if result.returncode:
        raise CargoCommandError(result.returncode)


class CargoCommandError(Exception):
    def __init__(self, exit_code: int) -> None:
        super().__init__(f"Cargo command failed with exit {exit_code}")
        self.exit_code = exit_code


def main() -> int:
    parser = argparse.ArgumentParser()
    subparsers = parser.add_subparsers(dest="command", required=True)
    prepare_parser = subparsers.add_parser("prepare")
    prepare_parser.add_argument("root_lock", type=Path)
    prepare_parser.add_argument("manifest", type=Path)
    build_parser = subparsers.add_parser("build")
    build_parser.add_argument("manifest", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "prepare":
            prepare(args.root_lock, args.manifest)
        elif args.command == "build":
            build(args.manifest)
    except CargoCommandError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return error.exit_code if error.exit_code >= 0 else 128 - error.exit_code
    except (OSError, ValueError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
