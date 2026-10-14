#!/usr/bin/env python3
"""Check every forced headless preset value against a generated CMake cache."""

from __future__ import annotations

import argparse
import pathlib
import re
import sys

PRESET_LINE = re.compile(
    r'^set\((\w+)\s+(.+?)\s+CACHE\s+(?:BOOL|INTERNAL|PATH|STRING)\s+""\s+FORCE\)$'
)


def read_preset(path: pathlib.Path, build_dir: pathlib.Path) -> dict[str, str]:
    expected: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        match = PRESET_LINE.match(line)
        if match:
            key, value = match.groups()
            if value.startswith('"') and value.endswith('"'):
                value = value[1:-1]
            if key == "CMAKE_INSTALL_PREFIX":
                value = value.replace("${CMAKE_BINARY_DIR}", str(build_dir))
            expected[key] = value
    if not expected:
        raise ValueError("headless preset has no FORCE-owned cache entries")
    return expected


def read_cache(path: pathlib.Path) -> dict[str, str]:
    actual: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#") and ":" in line and "=" in line:
            key = line.split(":", 1)[0]
            actual[key] = line.split("=", 1)[1]
    return actual


def verify(preset: pathlib.Path, cache: pathlib.Path, build_dir: pathlib.Path) -> int:
    expected = read_preset(preset, build_dir)
    actual = read_cache(cache)
    mismatches = [
        (key, actual.get(key), value)
        for key, value in expected.items()
        if actual.get(key) != value
    ]
    if mismatches:
        for key, got, wanted in mismatches:
            print(
                f"headless preset/cache mismatch for {key}: {got!r} != {wanted!r}",
                file=sys.stderr,
            )
        return 1
    print(f"BLENDER_PRESET_CACHE_OK entries={len(expected)}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--preset", required=True, type=pathlib.Path)
    parser.add_argument("--cache", required=True, type=pathlib.Path)
    parser.add_argument("--build-dir", required=True, type=pathlib.Path)
    args = parser.parse_args()
    try:
        return verify(args.preset, args.cache, args.build_dir)
    except (OSError, ValueError) as exc:
        print(str(exc), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
