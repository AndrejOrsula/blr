#!/usr/bin/env python3
"""Verify staged Blender GUI assets, including the exact startup keyconfig set.

The asset root must hold exactly the copied headless tree plus the recorded GUI additions. The
headless tree is checked against the reviewed asset lock (`runtime-assets.lock.tsv`), whose
canonical manifest must hash to both `pins.json` `runtime_assets.manifest_sha256` and the GUI
manifest's `headless_manifest_sha256`.
"""

import argparse
import hashlib
import importlib.util
import json
import os
import re
from pathlib import Path, PurePosixPath

RUNTIME_DIR = Path(__file__).resolve().parents[1]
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


def load_headless_staging():
    """Load the headless stager, which owns the asset lock reader and canonical manifest bytes."""
    spec = importlib.util.spec_from_file_location(
        "blr_stage_runtime_assets", RUNTIME_DIR / "stage-runtime-assets.py"
    )
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def raise_walk_error(error: OSError) -> None:
    raise error


def headless_lock(
    pins: dict, lock_path: Path, manifest: dict
) -> dict[str, tuple[int, str]]:
    """Return the pinned headless rows the GUI manifest says its root was copied from."""
    staging = load_headless_staging()
    asset_pins = pins.get("runtime_assets")
    if not isinstance(asset_pins, dict):
        fail("pins.json lacks the headless runtime asset pins")
    if lock_path.is_symlink() or not lock_path.is_file():
        fail(f"headless runtime asset lock is missing or not regular: {lock_path}")
    if sha256(lock_path) != asset_pins.get("lock_sha256"):
        fail("headless runtime asset lock SHA-256 differs from pins.json")
    lock = staging.verifier.read_tsv(lock_path)
    digest = hashlib.sha256(
        staging.canonical_manifest(asset_pins.get("embed"), lock)
    ).hexdigest()
    if digest != asset_pins.get("manifest_sha256"):
        fail(
            "headless runtime asset lock does not produce the pinned headless manifest"
        )
    if manifest.get("headless_manifest_sha256") != digest:
        fail("GUI runtime assets were staged from a different headless manifest")
    count = manifest.get("headless_file_count")
    if not isinstance(count, int) or isinstance(count, bool) or count != len(lock):
        fail("GUI runtime asset manifest has a wrong headless file count")
    return lock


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
    parser.add_argument("--pins", type=Path, default=RUNTIME_DIR / "pins.json")
    parser.add_argument(
        "--lock", type=Path, default=RUNTIME_DIR / "runtime-assets.lock.tsv"
    )
    args = parser.parse_args()
    pins = json.loads(args.pins.read_text(encoding="utf-8"))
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
        or manifest.get("blender_revision") != pins["blender"]["revision"]
    ):
        fail("GUI runtime asset manifest does not match the pinned Blender source")
    rows = manifest.get("added_files")
    if not isinstance(rows, list):
        fail("GUI runtime asset manifest has invalid added_files")
    lock = headless_lock(pins, args.lock, manifest)

    paths: dict[str, tuple[int, str]] = {}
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
        paths[relative] = (size, digest)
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

    # The root holds the copied headless tree and the GUI additions, and nothing else.
    expected = paths.keys() | lock.keys()
    expected_dirs = {
        parent.as_posix()
        for name in expected
        for parent in PurePosixPath(name).parents
        if parent.as_posix() != "."
    }
    present = set()
    for directory, directories, filenames in os.walk(
        root, onerror=raise_walk_error, followlinks=False
    ):
        parent = Path(directory)
        for name in directories:
            path = parent / name
            if path.is_symlink():
                fail(f"GUI runtime asset directory is symlinked: {path}")
            if path.relative_to(root).as_posix() not in expected_dirs:
                fail(f"GUI runtime asset directory is unrecorded: {path}")
        for name in filenames:
            path = parent / name
            if path.is_symlink() or not path.is_file():
                fail(f"GUI runtime asset is symlinked or not regular: {path}")
            present.add(path.relative_to(root).as_posix())
    if present != expected:
        fail(
            "GUI runtime asset tree differs from the headless lock and GUI additions: "
            f"missing={sorted(expected - present)[:5]} extra={sorted(present - expected)[:5]}"
        )
    for name, (size, digest) in sorted(lock.items()):
        if name in paths:
            # stage-gui-assets.py only overlays a headless file with identical bytes.
            if paths[name] != (size, digest):
                fail(
                    f"GUI addition differs from the headless asset it overlays: {name}"
                )
            continue
        target = root.joinpath(*PurePosixPath(name).parts)
        if (
            not target.is_file()
            or target.stat().st_size != size
            or sha256(target) != digest
        ):
            fail(
                f"copied headless runtime asset differs from the pinned headless manifest: {name}"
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
        f"GUI_ASSET_VERIFICATION_OK files={len(rows)} headless={len(lock)} "
        f"keyconfig={len(KEYCONFIG_PATHS)}"
    )


if __name__ == "__main__":
    main()
