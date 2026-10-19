#!/usr/bin/env python3
"""Check offline Cargo lock expansion against its seed and resolved metadata."""

from __future__ import annotations

import json
import re
import sys
import tomllib
from pathlib import Path

REGISTRY = "registry+"
GIT = "git+"
CHECKSUM = re.compile(r"^[0-9a-f]{64}$")


def read_lock(path: Path) -> list[dict[str, object]]:
    try:
        with path.open("rb") as stream:
            document = tomllib.load(stream)
        packages = document["package"]
        if not isinstance(packages, list):
            raise ValueError("package field is not an array")
        for package in packages:
            if not isinstance(package, dict):
                raise ValueError("package entry is not a table")
            if not isinstance(package.get("name"), str) or not isinstance(
                package.get("version"), str
            ):
                raise ValueError("package entry has no string name/version")
            source = package.get("source")
            if source is not None and not isinstance(source, str):
                raise ValueError("package source is not a string")
            if source is not None and not source.startswith((REGISTRY, GIT)):
                raise ValueError(f"unrecognized package source {source!r}")
            checksum = package.get("checksum")
            if checksum is not None and (
                not isinstance(checksum, str) or CHECKSUM.fullmatch(checksum) is None
            ):
                raise ValueError(
                    "package checksum is not 64 lowercase hexadecimal digits"
                )
        return packages
    except (OSError, KeyError, tomllib.TOMLDecodeError, ValueError) as error:
        raise ValueError(f"cannot inspect Cargo.lock {path}: {error}") from error


def read_metadata(path: Path) -> list[dict[str, object]]:
    try:
        with path.open(encoding="utf-8") as stream:
            document = json.load(stream)
        packages = document["packages"]
        if not isinstance(packages, list):
            raise ValueError("metadata packages field is not an array")
        if not packages:
            raise ValueError("metadata packages array is empty")
        for package in packages:
            if not isinstance(package, dict):
                raise ValueError("metadata package entry is not an object")
            if not isinstance(package.get("name"), str) or not isinstance(
                package.get("version"), str
            ):
                raise ValueError("metadata package entry has no string name/version")
            source = package.get("source")
            if source is not None and not isinstance(source, str):
                raise ValueError("metadata package source is not a string")
            if source is not None and not source.startswith((REGISTRY, GIT)):
                raise ValueError(f"unrecognized metadata package source {source!r}")
        return packages
    except (OSError, KeyError, json.JSONDecodeError, ValueError) as error:
        raise ValueError(f"cannot inspect Cargo metadata {path}: {error}") from error


def identity(package: dict[str, object]) -> tuple[str, str, str]:
    source = package.get("source")
    if not isinstance(source, str):
        raise ValueError("external package has no string source")
    return str(package["name"]), str(package["version"]), source


def main() -> int:
    if len(sys.argv) != 5:
        print(
            "usage: check_lock.py SEED_LOCK RESOLVED_LOCK SEED_METADATA RESOLVED_METADATA",
            file=sys.stderr,
        )
        return 2
    seed_path, resolved_path, seed_metadata_path, resolved_metadata_path = map(
        Path, sys.argv[1:]
    )
    try:
        seed = read_lock(seed_path)
        resolved = read_lock(resolved_path)
        seed_metadata = read_metadata(seed_metadata_path)
        resolved_metadata = read_metadata(resolved_metadata_path)
        seed_external = [
            package
            for package in seed_metadata
            if isinstance(package.get("source"), str)
            and package["source"].startswith((REGISTRY, GIT))
        ]
        resolved_external = [
            package
            for package in resolved_metadata
            if isinstance(package.get("source"), str)
            and package["source"].startswith((REGISTRY, GIT))
        ]
        if not seed_external or not resolved_external:
            raise ValueError("metadata must resolve at least one registry/git package")
        for label, metadata in (
            ("seed", seed_metadata),
            ("resolved", resolved_metadata),
        ):
            names = {package["name"] for package in metadata}
            missing_local = {"blr", "blr_sys"} - names
            if missing_local:
                raise ValueError(
                    f"{label} metadata is missing expected local packages: "
                    f"{', '.join(sorted(missing_local))}"
                )
        seed_packages = {
            identity(package): package
            for package in seed
            if isinstance(package.get("source"), str)
        }
        resolved_packages = {
            identity(package): package
            for package in resolved
            if isinstance(package.get("source"), str)
        }
        for key, package in resolved_packages.items():
            pinned = seed_packages.get(key)
            if pinned is None:
                raise ValueError(
                    "resolved registry/git package is absent from seed: "
                    f"{key[0]} {key[1]} ({key[2]})"
                )
            source = key[2]
            checksum = package.get("checksum")
            if source.startswith(REGISTRY):
                if not isinstance(checksum, str) or checksum != pinned.get("checksum"):
                    raise ValueError(
                        "resolved registry checksum differs from seed: "
                        f"{key[0]} {key[1]} ({source})"
                    )
            elif checksum != pinned.get("checksum"):
                raise ValueError(
                    "resolved git checksum differs from seed: "
                    f"{key[0]} {key[1]} ({source})"
                )

        for package in seed_metadata:
            source = package.get("source")
            if isinstance(source, str) and source.startswith((REGISTRY, GIT)):
                key = identity(package)
                if key not in seed_packages:
                    raise ValueError(
                        "seed metadata package is absent from seed Cargo.lock: "
                        f"{key[0]} {key[1]} ({key[2]})"
                    )

        for package in resolved_metadata:
            source = package.get("source")
            if isinstance(source, str) and source.startswith((REGISTRY, GIT)):
                key = identity(package)
                if key not in resolved_packages:
                    raise ValueError(
                        "resolved metadata package is absent from Cargo.lock: "
                        f"{key[0]} {key[1]} ({key[2]})"
                    )
    except ValueError as error:
        print(f"consumer lock pin check: FAIL — {error}", file=sys.stderr)
        return 1
    print(
        "consumer lock pin check: PASS — resolved registry/git versions, sources, and checksums match the seed"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
