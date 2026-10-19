#!/usr/bin/env python3
"""Stage exact Blender 5.2 GUI datafiles beside the verified headless assets."""

from __future__ import annotations

import argparse
import ctypes
import errno
import hashlib
import json
import os
import shutil
import stat
import subprocess
import tempfile
from pathlib import Path

BASE = json.loads(
    (Path(__file__).resolve().parents[1] / "pins.json").read_text(encoding="utf-8")
)["blender"]["revision"]
GUI_PATHS = (
    "release/datafiles/startup.blend",
    "release/datafiles/fonts",
    "release/datafiles/icons",
    "release/datafiles/icons_blend",
    "release/datafiles/icons_svg",
    "release/datafiles/cursors",
    "release/datafiles/splash.png",
    "release/datafiles/studiolights",
    "scripts/startup/bl_app_templates_system",
    "scripts/presets/keyconfig",
    "scripts/templates_py",
    "scripts/templates_toml",
)
OPTIONAL_PATHS = ("release/datafiles/userdef",)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def files_below(root: Path, source: Path) -> list[Path]:
    if source.is_symlink():
        raise SystemExit(f"symlinked source asset is not accepted: {source}")
    if source.is_file():
        return [source]
    if not source.is_dir():
        raise SystemExit(f"asset root is missing or not a directory: {source}")
    result = []
    for directory, directories, filenames in os.walk(source, followlinks=False):
        parent = Path(directory)
        for name in sorted(directories):
            path = parent / name
            if path.is_symlink():
                raise SystemExit(
                    f"symlinked source asset directory is not accepted: {path}"
                )
        for name in sorted(filenames):
            path = parent / name
            if path.is_symlink():
                raise SystemExit(f"symlinked source asset is not accepted: {path}")
            resolved = path.resolve(strict=True)
            if not resolved.is_relative_to(root) or not resolved.is_file():
                raise SystemExit(
                    f"asset escapes pinned Blender source or is not a regular file: {path}"
                )
            result.append(path)
    return sorted(result)


def source_revision(root: Path) -> str:
    result = subprocess.run(
        ["git", "-C", str(root), "rev-parse", "HEAD"],
        check=True,
        text=True,
        capture_output=True,
    )
    return result.stdout.strip()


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


def publish_directory(staged: Path, output: Path) -> None:
    renameat2 = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    if renameat2 is None:
        raise SystemExit("atomic no-overwrite directory publication is unavailable")
    renameat2.argtypes = [
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_uint,
    ]
    renameat2.restype = ctypes.c_int
    result = renameat2(-100, os.fsencode(staged), -100, os.fsencode(output), 1)
    if result != 0:
        code = ctypes.get_errno()
        if code == errno.EEXIST:
            raise SystemExit(f"output directory appeared before publication: {output}")
        raise OSError(code, os.strerror(code), str(output))


def verify_headless_assets(base: Path) -> dict:
    manifest_path = base / "MANIFEST.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    root = base / "root"
    if root.is_symlink() or not root.is_dir():
        raise SystemExit("headless runtime asset root is missing or symlinked")
    expected = {}
    for row in manifest.get("files", []):
        relative = Path(row["path"])
        if relative.is_absolute() or ".." in relative.parts:
            raise SystemExit(f"unsafe path in headless asset manifest: {relative}")
        path = root / relative
        if path.is_symlink() or not path.is_file():
            raise SystemExit(f"headless runtime asset missing or symlinked: {path}")
        if path.stat().st_size != row["bytes"] or sha256(path) != row["sha256"]:
            raise SystemExit(
                f"headless runtime asset differs from its manifest: {path}"
            )
        expected[relative.as_posix()] = True
    actual = set()
    for directory, directories, filenames in os.walk(root, followlinks=False):
        parent = Path(directory)
        for name in directories:
            if (parent / name).is_symlink():
                raise SystemExit(
                    f"headless runtime asset directory is symlinked: {parent / name}"
                )
        for name in filenames:
            path = parent / name
            if path.is_symlink() or not path.is_file():
                raise SystemExit(
                    f"headless runtime asset is symlinked or not regular: {path}"
                )
            actual.add(path.relative_to(root).as_posix())
    if actual != expected.keys():
        missing = sorted(expected.keys() - actual)
        extra = sorted(actual - expected.keys())
        raise SystemExit(
            f"headless asset enumeration differs: missing={missing[:3]} extra={extra[:3]}"
        )
    return manifest


def source_bytes(root: Path, path: Path, lfs_cache: Path) -> tuple[bytes, str | None]:
    relative = path.relative_to(root).as_posix()
    committed = subprocess.check_output(
        ["git", "-C", str(root), "cat-file", "blob", f"HEAD:{relative}"]
    )
    if committed.startswith(b"version https://git-lfs.github.com/spec/v1\n"):
        fields = dict(
            line.split(" ", 1)
            for line in committed.decode("ascii").splitlines()
            if " " in line
        )
        expected_hash = fields.get("oid", "").removeprefix("sha256:")
        expected_size = int(fields.get("size", "0"))
        materialized = subprocess.run(
            ["git", "-C", str(root), "-c", f"lfs.storage={lfs_cache}", "lfs", "smudge"],
            input=committed,
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
        actual_hash = hashlib.sha256(materialized).hexdigest()
        if actual_hash != expected_hash or len(materialized) != expected_size:
            raise SystemExit(f"Git LFS payload differs from pinned pointer: {relative}")
        return materialized, expected_hash
    committed_hash = subprocess.check_output(
        ["git", "-C", str(root), "rev-parse", f"HEAD:{relative}"], text=True
    ).strip()
    materialized = path.read_bytes()
    git_hash = (
        subprocess.check_output(
            ["git", "-C", str(root), "hash-object", "--stdin"], input=materialized
        )
        .decode()
        .strip()
    )
    if git_hash != committed_hash:
        raise SystemExit(f"asset differs from pinned Blender source: {relative}")
    return materialized, None


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--source-dir", required=True, type=Path)
    parser.add_argument("--headless-assets", required=True, type=Path)
    parser.add_argument("--gui-driver", required=True, type=Path)
    parser.add_argument("--lfs-cache", required=True, type=Path)
    parser.add_argument("--output-dir", required=True, type=Path)
    args = parser.parse_args()
    if any(
        not path.is_absolute()
        for path in (
            args.source_dir,
            args.headless_assets,
            args.gui_driver,
            args.lfs_cache,
            args.output_dir,
        )
    ):
        raise SystemExit("all GUI asset staging paths must be absolute")

    source = canonical(args.source_dir, "source-dir", strict=True)
    base = canonical(args.headless_assets, "headless-assets", strict=True)
    lfs_cache = canonical(args.lfs_cache, "lfs-cache", strict=True)
    lfs_receipt = lfs_cache.parent / f"gui-lfs-fetch-receipt-{lfs_cache.name}.json"
    if not lfs_receipt.is_file():
        raise SystemExit(f"isolated LFS cache lacks its fetch receipt: {lfs_receipt}")
    lfs_metadata = json.loads(lfs_receipt.read_text(encoding="utf-8"))
    if (
        lfs_metadata.get("schema") != "blr-blender-gui-lfs-fetch-v1"
        or lfs_metadata.get("blender_revision") != BASE
        or Path(lfs_metadata.get("cache", "")).resolve() != lfs_cache
    ):
        raise SystemExit(
            "LFS fetch receipt does not match the pinned source and selected cache"
        )
    if args.gui_driver.is_symlink():
        raise SystemExit("GUI startup driver must not be a symlink")
    driver = args.gui_driver.resolve(strict=True)
    output = canonical(args.output_dir, "output-dir", strict=False)
    repo = Path(__file__).resolve().parents[3]
    for path in (source, base, lfs_cache, output):
        if path == repo or repo in path.parents:
            raise SystemExit(
                f"GUI source, caches, and staged outputs must stay outside the repository: {path}"
            )
    if output.exists():
        raise SystemExit(f"output directory must be absent: {output}")
    for label, path in (
        ("Blender source", source),
        ("headless assets", base),
        ("LFS cache", lfs_cache),
    ):
        disjoint(output, "output", path, label)
    disjoint(source, "Blender source", base, "headless assets")
    disjoint(source, "Blender source", lfs_cache, "LFS cache")
    disjoint(base, "headless assets", lfs_cache, "LFS cache")
    if source_revision(source) != BASE:
        raise SystemExit("source is not the pinned Blender base revision")
    if (
        not (base / "MANIFEST.json").is_file()
        or not (base / "root/5.2/datafiles").is_dir()
    ):
        raise SystemExit(
            "headless runtime assets lack their manifest or Blender datafiles"
        )
    if not driver.is_file():
        raise SystemExit("GUI startup driver must be a regular file")
    base_manifest = verify_headless_assets(base)
    output.parent.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(
        prefix="blr-gui-assets-", dir=output.parent
    ) as temporary:
        temporary_root = Path(temporary)
        stage = temporary_root / "root"
        staged_output = temporary_root / "output"
        staged_output.mkdir(mode=0o700)
        shutil.copytree(base / "root", stage, symlinks=True)
        driver_target = stage / "gui/session_driver.py"
        driver_target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(driver, driver_target)
        manifest_rows = []
        manifest_rows.append(
            {
                "path": "gui/session_driver.py",
                "source_path": str(driver),
                "size": driver_target.stat().st_size,
                "sha256": sha256(driver_target),
                "git_lfs_sha256": None,
                "source_sha256": sha256(driver),
            }
        )
        required = [*GUI_PATHS]
        present_optional = [item for item in OPTIONAL_PATHS if (source / item).exists()]
        required.extend(present_optional)
        for relative in required:
            src = source / relative
            if not src.exists():
                raise SystemExit(f"required GUI source asset is missing: {src}")
            destinations = files_below(source, src)
            rel = Path(relative)
            if relative.startswith("release/datafiles/"):
                destination_root = stage / "5.2/datafiles"
                rel = rel.relative_to("release/datafiles")
            else:
                destination_root = stage / "5.2"
            for file in destinations:
                target = (
                    destination_root / rel / file.relative_to(src)
                    if src.is_dir()
                    else destination_root / rel
                )
                target.parent.mkdir(parents=True, exist_ok=True)
                data, lfs_sha = source_bytes(source, file, lfs_cache)
                if target.exists():
                    if (
                        target.is_symlink()
                        or not target.is_file()
                        or target.read_bytes() != data
                    ):
                        raise SystemExit(
                            f"GUI datafile differs from verified headless asset: {target}"
                        )
                else:
                    target.write_bytes(data)
                source_sha = hashlib.sha256(data).hexdigest()
                manifest_rows.append(
                    {
                        "path": str(target.relative_to(stage)),
                        "source_path": str(file.relative_to(source)),
                        "size": target.stat().st_size,
                        "sha256": sha256(target),
                        "git_lfs_sha256": lfs_sha,
                        "source_sha256": source_sha,
                    }
                )
        payload = {
            "schema": "blr-blender-gui-assets-v1",
            "blender_revision": source_revision(source),
            "headless_manifest_sha256": sha256(base / "MANIFEST.json"),
            "lfs_fetch_receipt_sha256": sha256(lfs_receipt),
            "headless_file_count": len(base_manifest["files"]),
            "added_files": sorted(manifest_rows, key=lambda row: row["path"]),
        }
        stage_manifest = temporary_root / "gui-assets-manifest.json"
        stage_manifest.write_text(
            json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        shutil.copytree(stage, staged_output / "root", symlinks=True)
        shutil.copy2(stage_manifest, staged_output / "MANIFEST.gui.json")
        for path in staged_output.rglob("*"):
            if path.is_file():
                os.chmod(path, stat.S_IRUSR | stat.S_IWUSR)
        publish_directory(staged_output, output)

    print(
        f"GUI_ASSETS_OK files={len(manifest_rows)} manifest={output / 'MANIFEST.gui.json'}"
    )


if __name__ == "__main__":
    main()
