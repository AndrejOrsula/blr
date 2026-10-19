#!/usr/bin/env python3
"""Hydrate only verified LFS data consumed by Blender's source build tools."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import stat
import subprocess
import tempfile
from pathlib import Path

BASE = json.loads(
    (Path(__file__).resolve().parents[1] / "pins.json").read_text(encoding="utf-8")
)["blender"]["revision"]
ALLOWED_PREFIXES = ("release/datafiles/", "scripts/startup/bl_app_templates_system/")


def canonical(path: Path, label: str, *, strict: bool) -> Path:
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


def reject_symlink_path(root: Path, relative: Path) -> Path:
    if relative.is_absolute() or ".." in relative.parts:
        raise SystemExit(f"unsafe LFS path: {relative}")
    target = root
    for part in relative.parts:
        target = target / part
        if target.is_symlink():
            raise SystemExit(f"symlinked LFS path component: {target}")
    resolved = target.resolve(strict=False)
    if not resolved.is_relative_to(root):
        raise SystemExit(f"LFS target escapes pinned source: {relative}")
    return target


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--source-dir", type=Path, required=True)
    parser.add_argument("--assets-manifest", type=Path, required=True)
    parser.add_argument("--lfs-cache", type=Path, required=True)
    args = parser.parse_args()

    source = canonical(args.source_dir, "source-dir", strict=True)
    manifest_path = canonical(args.assets_manifest, "assets-manifest", strict=True)
    lfs_cache = canonical(args.lfs_cache, "lfs-cache", strict=True)
    repo = Path(__file__).resolve().parents[3]
    if source == repo or repo in source.parents:
        raise SystemExit("Blender source must stay outside the repository checkout")
    if lfs_cache == repo or repo in lfs_cache.parents:
        raise SystemExit("LFS cache must stay outside the repository checkout")
    if manifest_path == repo or repo in manifest_path.parents:
        raise SystemExit("GUI asset manifest must stay outside the repository checkout")
    disjoint(source, "source-dir", lfs_cache, "lfs-cache")
    disjoint(source, "source-dir", manifest_path, "assets-manifest")
    disjoint(lfs_cache, "lfs-cache", manifest_path, "assets-manifest")
    receipt = canonical(
        source.parent / "gui-compiled-lfs-hydration.json",
        "hydration receipt",
        strict=False,
    )
    if receipt.exists():
        raise SystemExit(f"hydration receipt must be absent: {receipt}")
    disjoint(receipt, "hydration receipt", source, "source-dir")
    disjoint(receipt, "hydration receipt", lfs_cache, "lfs-cache")
    disjoint(receipt, "hydration receipt", manifest_path, "assets-manifest")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if (
        manifest.get("schema") != "blr-blender-gui-assets-v1"
        or manifest.get("blender_revision") != BASE
    ):
        raise SystemExit("GUI asset manifest does not match pinned Blender source")
    revision = subprocess.check_output(
        ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
    ).strip()
    if revision != manifest["blender_revision"]:
        raise SystemExit("source checkout moved from manifest revision")

    hydrated = []
    for row in manifest["added_files"]:
        relative = row["source_path"]
        if not relative.startswith(ALLOWED_PREFIXES) or not row.get("git_lfs_sha256"):
            continue
        target = reject_symlink_path(source, Path(relative))
        pointer = subprocess.check_output(
            ["git", "-C", str(source), "cat-file", "blob", f"HEAD:{relative}"]
        )
        if not pointer.startswith(b"version https://git-lfs.github.com/spec/v1\n"):
            raise SystemExit(f"expected committed LFS pointer: {relative}")
        fields = dict(
            line.split(" ", 1)
            for line in pointer.decode("ascii").splitlines()
            if " " in line
        )
        oid = fields.get("oid", "").removeprefix("sha256:")
        size = int(fields.get("size", "0"))
        if oid != row["git_lfs_sha256"] or size != row["size"]:
            raise SystemExit(f"LFS pointer differs from staged manifest: {relative}")
        payload = subprocess.run(
            [
                "git",
                "-C",
                str(source),
                "-c",
                f"lfs.storage={lfs_cache}",
                "lfs",
                "smudge",
            ],
            input=pointer,
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
        digest = hashlib.sha256(payload).hexdigest()
        if digest != oid or len(payload) != size or digest != row["sha256"]:
            raise SystemExit(
                f"LFS bytes fail OID/size/staged hash verification: {relative}"
            )
        if target.exists():
            current = target.read_bytes()
            if current == payload:
                hydrated.append(
                    {
                        "path": relative,
                        "size": size,
                        "sha256": digest,
                        "already_hydrated": True,
                    }
                )
                continue
            if current != pointer:
                raise SystemExit(
                    f"existing input is neither the committed pointer nor verified payload: {relative}"
                )
        if not target.parent.is_dir():
            raise SystemExit(
                f"LFS target parent is missing or not a directory: {relative}"
            )
        fd, temporary_name = tempfile.mkstemp(
            prefix=f".{target.name}.blr-hydrate-", dir=target.parent
        )
        try:
            with os.fdopen(fd, "wb") as stream:
                stream.write(payload)
                stream.flush()
                os.fsync(stream.fileno())
            if target.is_symlink() or not stat.S_ISREG(target.lstat().st_mode):
                raise SystemExit(
                    f"LFS target changed type before replacement: {relative}"
                )
            os.replace(temporary_name, target)
        finally:
            if os.path.exists(temporary_name):
                os.unlink(temporary_name)
        hydrated.append({"path": relative, "size": size, "sha256": digest})

    if len(hydrated) != 195:
        raise SystemExit(f"expected 195 selected LFS paths, hydrated {len(hydrated)}")
    payload = {
        "schema": "blr-blender-gui-compiled-lfs-hydration-v1",
        "blender_revision": revision,
        "manifest_sha256": hashlib.sha256(manifest_path.read_bytes()).hexdigest(),
        "lfs_cache": str(lfs_cache),
        "hydrated_file_count": len(hydrated),
        "files": hydrated,
    }
    fd, receipt_temporary = tempfile.mkstemp(
        prefix=".gui-compiled-lfs-hydration-", dir=receipt.parent
    )
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            json.dump(payload, stream, indent=2, sort_keys=True)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        if receipt.exists() or receipt.is_symlink():
            raise SystemExit(f"hydration receipt appeared during processing: {receipt}")
        os.replace(receipt_temporary, receipt)
    finally:
        if os.path.exists(receipt_temporary):
            os.unlink(receipt_temporary)
    print(f"GUI_COMPILED_LFS_HYDRATED files={len(hydrated)} receipt={receipt}")


if __name__ == "__main__":
    main()
