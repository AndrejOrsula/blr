#!/usr/bin/env python3
"""Drop CMake cache entries derived from a previous sysroot before a headless reconfigure.

CMake keeps found package directories, libraries and archives across reconfigures, so moving an
existing build tree to another sysroot root would keep linking against the old root. The cache
records the root in CMAKE_PREFIX_PATH and CMAKE_FIND_ROOT_PATH; when that root changes, every entry
whose value names a path under the old root is removed so the next configure finds it again under
the new one. A cache that does not record one identical root in both entries is rejected.
"""

from __future__ import annotations

import argparse
import os
import pathlib
import re
import sys
import tempfile

ROOT_KEYS = ("CMAKE_PREFIX_PATH", "CMAKE_FIND_ROOT_PATH")
PROPERTY_SUFFIXES = ("-ADVANCED", "-MODIFIED", "-STRINGS")
ENTRY = re.compile(r'^(?P<key>"[^"]*"|[^:=]+):(?P<type>[A-Za-z_]+)=(?P<value>.*)$')


def entry(line: str) -> re.Match[str] | None:
    if not line or line.startswith(("#", "//")):
        return None
    return ENTRY.match(line)


def recorded_root(lines: list[str]) -> str:
    """Return the one root configure-blender.sh records in both root entries."""
    values = {
        match["key"]: match["value"]
        for match in map(entry, lines)
        if match and match["key"] in ROOT_KEYS
    }
    roots = set(values.values())
    if len(values) != len(ROOT_KEYS) or len(roots) != 1:
        raise ValueError(
            "CMake cache does not record one sysroot root in "
            + " and ".join(ROOT_KEYS)
            + "; use a clean configure"
        )
    (root,) = roots
    if not root.startswith("/") or ";" in root:
        raise ValueError(f"CMake cache records an unsupported sysroot root {root!r}")
    return root


def invalidate(cache: pathlib.Path, sysroot: pathlib.Path) -> list[str]:
    """Return the removed keys; an unchanged root leaves the file untouched."""
    new_root = str(sysroot)
    if not sysroot.is_absolute():
        raise ValueError("sysroot must be an absolute path")
    text = cache.read_text(encoding="utf-8")
    lines = text.splitlines()
    old_root = recorded_root(lines)
    if old_root == new_root:
        return []
    # The old root must start a path: at the value start or after a list, option or bracket
    # separator, optionally as the attached argument of an option such as -I, -L or -isystem.
    # It must end at a path separator, a value separator or the value end; any other following
    # character names a different directory.
    names_old_root = re.compile(
        r"(?:^|[\s;=\[(,:\"'])(?:--?[A-Za-z][\w-]*)?"
        + re.escape(old_root)
        + r"(?=$|[/\s;\]),:\"'])"
    )
    stale = {
        match["key"]
        for match in map(entry, lines)
        if match
        and match["key"] not in ROOT_KEYS
        and names_old_root.search(match["value"])
    }
    stale |= {
        match["key"]
        for match in map(entry, lines)
        if match
        and any(
            match["key"] == key + suffix
            for key in stale
            for suffix in PROPERTY_SUFFIXES
        )
    }
    kept: list[str] = []
    help_lines: list[str] = []
    skip_blank = False
    for line in lines:
        if line.startswith("//"):
            help_lines.append(line)
            continue
        match = entry(line)
        if match and match["key"] in stale:
            help_lines.clear()
            skip_blank = True
            continue
        if skip_blank and not line:
            skip_blank = False
            continue
        skip_blank = False
        if match and match["key"] in ROOT_KEYS:
            line = f"{match['key']}:{match['type']}={new_root}"
        kept += [*help_lines, line]
        help_lines.clear()
    kept += help_lines
    with tempfile.NamedTemporaryFile(
        "w", encoding="utf-8", dir=cache.parent, prefix=".CMakeCache.", delete=False
    ) as stream:
        temporary = pathlib.Path(stream.name)
        try:
            stream.write("\n".join(kept) + "\n")
            stream.flush()
            os.chmod(temporary, cache.stat().st_mode & 0o7777)
        except BaseException:
            temporary.unlink()
            raise
    try:
        os.replace(temporary, cache)
    except BaseException:
        temporary.unlink()
        raise
    return sorted(stale)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--cache", required=True, type=pathlib.Path)
    parser.add_argument("--sysroot", required=True, type=pathlib.Path)
    args = parser.parse_args()
    try:
        removed = invalidate(args.cache, args.sysroot)
    except (OSError, ValueError) as exc:
        print(str(exc), file=sys.stderr)
        return 2
    if removed:
        print(
            f"BLENDER_SYSROOT_CACHE_INVALIDATED root={args.sysroot} removed={len(removed)}"
        )
    else:
        print(f"BLENDER_SYSROOT_CACHE_UNCHANGED root={args.sysroot}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
