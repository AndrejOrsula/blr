#!/usr/bin/env python3
"""Create a deterministic inventory of every changed Blender source path."""

import argparse
import hashlib
import json
import os
import stat
import subprocess
import sys
from pathlib import Path


def canonical_path(path: Path, label: str, *, strict: bool) -> Path:
    if not path.is_absolute():
        raise SystemExit(f"{label} must be an absolute path")
    current = Path(path.anchor)
    for part in path.parts[1:]:
        current /= part
        if current.is_symlink():
            raise SystemExit(f"{label} has a symlink path component: {current}")
    return path.resolve(strict=strict)


def disjoint(left: Path, left_name: str, right: Path, right_name: str) -> None:
    if left == right or left in right.parents or right in left.parents:
        raise SystemExit(f"{left_name} and {right_name} must be disjoint")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source-dir", type=Path, required=True)
    parser.add_argument("--assets-manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    source = canonical_path(args.source_dir, "source-dir", strict=True)
    manifest_path = canonical_path(args.assets_manifest, "assets-manifest", strict=True)
    repo = Path(__file__).resolve().parents[3]
    if source == repo or repo in source.parents:
        raise SystemExit("Blender GUI source must stay outside the repository checkout")
    if args.output:
        output = canonical_path(args.output, "output", strict=False)
        if output == repo or repo in output.parents:
            raise SystemExit(
                "source inventory output must stay outside the repository checkout"
            )
        disjoint(source, "source-dir", output, "output")
        disjoint(manifest_path, "assets-manifest", output, "output")
        if output.exists():
            raise SystemExit("source inventory output must be absent")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    revision = subprocess.check_output(
        ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
    ).strip()
    if (
        manifest.get("schema") != "blr-blender-gui-assets-v1"
        or manifest.get("blender_revision") != revision
    ):
        raise SystemExit("GUI asset manifest does not match the pinned source revision")
    lfs_records = []
    lfs_paths = set()
    for item in manifest.get("added_files", []):
        oid = item.get("git_lfs_sha256")
        if not oid:
            continue
        relative = item.get("source_path", "")
        relpath = Path(relative)
        if (
            not relative
            or relpath.is_absolute()
            or ".." in relpath.parts
            or relative in lfs_paths
        ):
            raise SystemExit(
                f"unsafe or duplicate LFS path in GUI asset manifest: {relative}"
            )
        target = source / relpath
        resolved = target.resolve(strict=True)
        if (
            not resolved.is_relative_to(source)
            or target.is_symlink()
            or not target.is_file()
        ):
            raise SystemExit(f"unsafe or missing GUI LFS source file: {relative}")
        pointer = subprocess.check_output(
            ["git", "-C", str(source), "cat-file", "blob", f"HEAD:{relative}"]
        )
        if not pointer.startswith(b"version https://git-lfs.github.com/spec/v1\n"):
            raise SystemExit(
                f"GUI asset manifest claims a non-LFS source path: {relative}"
            )
        fields = dict(
            line.split(" ", 1)
            for line in pointer.decode("ascii").splitlines()
            if " " in line
        )
        committed_oid = fields.get("oid", "").removeprefix("sha256:")
        committed_size = int(fields.get("size", "0"))
        if (
            committed_oid != oid
            or committed_size != item.get("size")
            or item.get("sha256") != oid
        ):
            raise SystemExit(
                f"GUI asset manifest differs from committed LFS pointer: {relative}"
            )
        if target.read_bytes() != pointer:
            digest = hashlib.sha256(target.read_bytes()).hexdigest()
            if target.stat().st_size != committed_size or digest != oid:
                raise SystemExit(
                    f"GUI LFS source is neither its pointer nor verified payload: {relative}"
                )
        lfs_paths.add(relative)
        lfs_records.append(
            {"path": relative, "oid_sha256": oid, "size": committed_size}
        )

    raw = subprocess.check_output(
        [
            "git",
            "-C",
            str(source),
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ]
    )
    fields, rows, index = raw.split(b"\0"), [], 0
    while index < len(fields) - 1:
        record = fields[index]
        index += 1
        if len(record) < 4 or record[2:3] != b" ":
            raise SystemExit("unexpected git status record")
        paths = [record[3:]]
        if b"R" in record[:2] or b"C" in record[:2]:
            paths.append(fields[index])
            index += 1
        for raw_path in paths:
            rel = raw_path.decode("utf-8", "strict")
            if rel in lfs_paths:
                continue
            path = source / rel
            if path.exists() and not path.is_symlink():
                head = subprocess.run(
                    ["git", "-C", str(source), "cat-file", "blob", f"HEAD:{rel}"],
                    capture_output=True,
                )
                if head.returncode == 0 and head.stdout.startswith(
                    b"version https://git-lfs.github.com/spec/v1\n"
                ):
                    raise SystemExit(
                        f"changed Git LFS path is missing from GUI asset manifest: {rel}"
                    )
            row = {"path": rel, "status": "changed"}
            if path.is_symlink():
                row.update(type="symlink", target=os.readlink(path))
            elif path.is_file():
                digest = hashlib.sha256()
                with path.open("rb") as stream:
                    for block in iter(lambda: stream.read(1024 * 1024), b""):
                        digest.update(block)
                mode = 0o755 if path.stat().st_mode & stat.S_IXUSR else 0o644
                row.update(
                    type="file",
                    mode=mode,
                    size=path.stat().st_size,
                    sha256=digest.hexdigest(),
                )
            elif not path.exists():
                row["type"] = "deleted"
            else:
                raise SystemExit(f"changed path is not a regular file: {rel}")
            rows.append(row)
    rows.sort(key=lambda row: (row["path"].encode(), row["status"]))
    payload = {
        "schema": "blr-source-content-inventory-v1",
        "head": revision,
        "files": rows,
        "lfs_assets": sorted(lfs_records, key=lambda row: row["path"].encode()),
    }
    canonical = json.dumps(
        payload, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode()
    payload["inventory_sha256"] = hashlib.sha256(canonical).hexdigest()
    encoded = json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        print(encoded, end="")
    print(
        f"GUI_SOURCE_INVENTORY_OK files={len(rows)} sha256={payload['inventory_sha256']}",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main()
