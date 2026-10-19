#!/usr/bin/env python3
"""Verify staged Blender GUI assets, including the exact startup keyconfig set."""

import argparse
import hashlib
import json
import os
import re
from pathlib import Path, PurePosixPath

BASE = json.loads(
    (Path(__file__).resolve().parents[1] / "pins.json").read_text(encoding="utf-8")
)["blender"]["revision"]
KEYCONFIG_PATHS = (
    "scripts/presets/keyconfig/Blender.py",
    "scripts/presets/keyconfig/Blender_27x.py",
    "scripts/presets/keyconfig/Industry_Compatible.py",
    "scripts/presets/keyconfig/keymap_data/blender_default.py",
    "scripts/presets/keyconfig/keymap_data/industry_compatible_data.py",
)


def fail(message: str) -> None:
    raise SystemExit(message)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def safe_relative(value: object, label: str) -> str:
    if not isinstance(value, str) or not value:
        fail(f"GUI asset manifest has invalid {label}")
    relative = PurePosixPath(value)
    if relative.is_absolute() or ".." in relative.parts or relative.as_posix() != value:
        fail(f"GUI asset manifest has unsafe {label}: {value}")
    return value


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runtime-assets", type=Path, required=True)
    args = parser.parse_args()
    assets = args.runtime_assets
    if (
        not assets.is_absolute()
        or assets.is_symlink()
        or assets.resolve(strict=True) != assets
    ):
        fail(
            f"GUI runtime assets must be an existing canonical absolute path: {assets}"
        )
    manifest_path = assets / "MANIFEST.gui.json"
    root = assets / "root"
    if (
        manifest_path.is_symlink()
        or not manifest_path.is_file()
        or root.is_symlink()
        or not root.is_dir()
    ):
        fail("GUI runtime assets lack a regular manifest or asset root")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if (
        manifest.get("schema") != "blr-blender-gui-assets-v1"
        or manifest.get("blender_revision") != BASE
    ):
        fail("GUI runtime asset manifest does not match the pinned Blender source")
    rows = manifest.get("added_files")
    if not isinstance(rows, list):
        fail("GUI runtime asset manifest has invalid added_files")

    paths: set[str] = set()
    source_paths: set[str] = set()
    for row in rows:
        if not isinstance(row, dict):
            fail("GUI runtime asset manifest has a malformed file row")
        relative = safe_relative(row.get("path"), "runtime path")
        raw_source = row.get("source_path")
        if (
            relative == "gui/session_driver.py"
            and isinstance(raw_source, str)
            and Path(raw_source).is_absolute()
        ):
            source_relative = raw_source
        else:
            source_relative = safe_relative(raw_source, "source path")
        size = row.get("size")
        digest = row.get("sha256")
        if relative in paths or source_relative in source_paths:
            fail("GUI runtime asset manifest has duplicate paths")
        if isinstance(size, bool) or not isinstance(size, int) or size < 0:
            fail(f"GUI runtime asset manifest has invalid size: {relative}")
        if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
            fail(f"GUI runtime asset manifest has invalid SHA-256: {relative}")
        target = root.joinpath(*PurePosixPath(relative).parts)
        current = root
        for part in PurePosixPath(relative).parts:
            current = current / part
            if current.is_symlink():
                fail(f"GUI runtime asset is symlinked: {current}")
        if (
            not target.is_file()
            or target.stat().st_size != size
            or sha256(target) != digest
        ):
            fail(f"GUI runtime asset differs from its manifest: {target}")
        paths.add(relative)
        source_paths.add(source_relative)
        if (
            source_relative.startswith("scripts/presets/keyconfig/")
            and relative != f"5.2/{source_relative}"
        ):
            fail(
                f"GUI keyconfig source is staged at an unexpected runtime path: {source_relative}"
            )

    expected_source = {
        f"scripts/presets/keyconfig/{name}"
        for name in (
            "Blender.py",
            "Blender_27x.py",
            "Industry_Compatible.py",
            "keymap_data/blender_default.py",
            "keymap_data/industry_compatible_data.py",
        )
    }
    missing = expected_source - source_paths
    if missing:
        fail(
            f"GUI runtime assets lack required keyconfig source files: {sorted(missing)}"
        )

    keyconfig_root = root / "5.2/scripts/presets/keyconfig"
    actual = set()
    if keyconfig_root.is_symlink() or not keyconfig_root.is_dir():
        fail("GUI runtime assets lack the staged keyconfig directory")
    for directory, directories, filenames in os.walk(keyconfig_root, followlinks=False):
        parent = Path(directory)
        for name in directories:
            if (parent / name).is_symlink():
                fail(f"GUI keyconfig directory is symlinked: {parent / name}")
        for name in filenames:
            path = parent / name
            if path.is_symlink() or not path.is_file():
                fail(f"GUI keyconfig entry is symlinked or not regular: {path}")
            actual.add(path.relative_to(root / "5.2").as_posix())
    if actual != set(KEYCONFIG_PATHS):
        fail(
            f"GUI keyconfig file set differs: missing={sorted(set(KEYCONFIG_PATHS) - actual)} extra={sorted(actual - set(KEYCONFIG_PATHS))}"
        )
    print(
        f"GUI_ASSET_VERIFICATION_OK files={len(rows)} keyconfig={len(KEYCONFIG_PATHS)}"
    )


if __name__ == "__main__":
    main()
