#!/usr/bin/env python3
"""Print one verified semicolon-ordered absolute archive list for GUI configure."""

import argparse
import hashlib
import json
from pathlib import Path

COUNTS = {"shaderc": 4, "tint": 48, "abseil": 9, "spirv": 2}


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dependencies-root", type=Path, required=True)
    parser.add_argument("--group", choices=COUNTS, required=True)
    args = parser.parse_args()
    root = args.dependencies_root.resolve(strict=True)
    if not args.dependencies_root.is_absolute():
        raise SystemExit("dependencies-root must be absolute")
    if args.group == "shaderc":
        receipt = json.loads(
            (root / "shaderc-unified/receipt.json").read_text(encoding="utf-8")
        )
        records = receipt.get("sysroot", {}).get("installed_archives", [])
        expected_base = "shaderc-unified"
    else:
        receipt = json.loads((root / "tint/receipt.json").read_text(encoding="utf-8"))
        records = [
            r
            for r in receipt.get("build", {}).get("archives", [])
            if r.get("group") == args.group
        ]
        expected_base = "tint"
    selected = [
        record
        for record in records
        if record.get("group", "shaderc" if args.group == "shaderc" else None)
        == args.group
    ]
    if len(selected) != COUNTS[args.group]:
        raise SystemExit(
            f"receipt has wrong {args.group} archive count: {len(selected)}"
        )
    paths = []
    for record in selected:
        if record.get("path_base") != expected_base:
            raise SystemExit(f"invalid archive path base for {args.group}")
        rel = Path(record["path"])
        if rel.is_absolute() or ".." in rel.parts:
            raise SystemExit("archive receipt path escapes dependencies-root")
        candidate = root / expected_base / rel
        if candidate.is_symlink():
            raise SystemExit(f"symlinked archive is forbidden: {candidate}")
        path = candidate.resolve(strict=True)
        if root not in path.parents or not path.is_file():
            raise SystemExit(f"unsafe archive path: {path}")
        if ";" in str(path):
            raise SystemExit("archive paths cannot contain semicolons")
        if path.stat().st_size != record["size_bytes"] or sha(path) != record["sha256"]:
            raise SystemExit(f"archive bytes differ from receipt: {path}")
        if "combined" in path.name.lower():
            raise SystemExit("combined shaderc archive is forbidden")
        paths.append(str(path))
    print(";".join(paths))


if __name__ == "__main__":
    main()
