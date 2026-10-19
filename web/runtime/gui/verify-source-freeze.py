#!/usr/bin/env python3
"""Fail closed unless a GUI source-freeze package binds its draft inputs exactly."""

import argparse
import hashlib
import json
import re
from pathlib import Path

BASE = json.loads(
    (Path(__file__).resolve().parents[1] / "pins.json").read_text(encoding="utf-8")
)["blender"]["revision"]
DRAFT_QUALIFICATION = (
    "draft; final source freeze pending GPU/runtime owner completion and root review"
)
FREEZE_QUALIFICATION = (
    "source frozen for build verification; browser qualification separate"
)
SOURCE_DISTRIBUTION = "private build delta and selected assets only; not a complete Blender source distribution"


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def fail(message: str) -> None:
    raise SystemExit(message)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--draft-receipt", type=Path, required=True)
    parser.add_argument("--freeze-receipt", type=Path, required=True)
    parser.add_argument("--patch", type=Path, required=True)
    parser.add_argument("--runtime-manifest", type=Path)
    args = parser.parse_args()
    draft_path, freeze_path, patch_path = (
        args.draft_receipt,
        args.freeze_receipt,
        args.patch,
    )
    for path in (draft_path, freeze_path, patch_path, args.runtime_manifest):
        if path is not None and (
            not path.is_absolute()
            or path.is_symlink()
            or path.resolve(strict=True) != path
        ):
            fail(
                f"GUI source-freeze input must be an existing canonical absolute path: {path}"
            )
    if (
        draft_path.parent != freeze_path.parent
        or patch_path != freeze_path.parent / "blender-gui-draft.patch"
    ):
        fail("GUI draft, freeze receipt, and patch must be the same packaged inputs")
    draft = json.loads(draft_path.read_text(encoding="utf-8"))
    draft_keys = {
        "schema",
        "qualification",
        "blender_base_revision",
        "patch_sha256",
        "patch_bytes",
        "allowlist_sha256",
        "assets_manifest_sha256",
        "added_source_paths",
        "inventory_sha256",
        "inventory",
        "patch",
        "source_distribution",
    }
    if (
        set(draft) != draft_keys
        or draft.get("schema") != "blr-runtime-gui-source-draft-v1"
        or draft.get("qualification") != DRAFT_QUALIFICATION
    ):
        fail("GUI source draft receipt has an invalid schema or qualification")
    if (
        draft.get("blender_base_revision") != BASE
        or draft.get("patch") != patch_path.name
        or draft.get("inventory") != "source-content-inventory.json"
        or draft.get("source_distribution") != SOURCE_DISTRIBUTION
    ):
        fail("GUI source draft receipt does not name the pinned source package")
    for name in (
        "patch_sha256",
        "allowlist_sha256",
        "assets_manifest_sha256",
        "inventory_sha256",
    ):
        if not isinstance(draft.get(name), str) or not re.fullmatch(
            r"[0-9a-f]{64}", draft[name]
        ):
            fail(f"GUI source draft receipt has invalid {name}")
    if (
        isinstance(draft.get("patch_bytes"), bool)
        or not isinstance(draft.get("patch_bytes"), int)
        or draft["patch_bytes"] <= 0
    ):
        fail("GUI source draft receipt has invalid patch_bytes")
    if (
        not isinstance(draft.get("added_source_paths"), list)
        or any(
            not isinstance(path, str) or not path
            for path in draft["added_source_paths"]
        )
        or draft["added_source_paths"]
        != sorted(
            set(draft["added_source_paths"]), key=lambda value: value.encode("utf-8")
        )
    ):
        fail("GUI source draft receipt has invalid added_source_paths")
    if (
        sha(patch_path) != draft["patch_sha256"]
        or patch_path.stat().st_size != draft["patch_bytes"]
    ):
        fail("GUI source patch differs from its draft receipt")
    freeze = json.loads(freeze_path.read_text(encoding="utf-8"))
    keys = {
        "schema",
        "qualification",
        "blender_base_revision",
        "patch_sha256",
        "patch_bytes",
        "allowlist_sha256",
        "allowlist",
        "assets_manifest_sha256",
        "assets_manifest",
        "inventory_sha256",
        "inventory",
        "draft_receipt_sha256",
        "draft_receipt",
        "patch",
        "source_distribution",
    }
    expected = {
        "schema": "blr-runtime-gui-source-freeze-v1",
        "qualification": FREEZE_QUALIFICATION,
        "blender_base_revision": draft["blender_base_revision"],
        "patch_sha256": draft["patch_sha256"],
        "patch_bytes": draft["patch_bytes"],
        "allowlist_sha256": draft["allowlist_sha256"],
        "allowlist": "source-allowlist.json",
        "assets_manifest_sha256": draft["assets_manifest_sha256"],
        "assets_manifest": "MANIFEST.gui.json",
        "inventory_sha256": draft["inventory_sha256"],
        "inventory": draft["inventory"],
        "draft_receipt_sha256": sha(draft_path),
        "draft_receipt": draft_path.name,
        "patch": draft["patch"],
        "source_distribution": draft["source_distribution"],
    }
    if set(freeze) != keys or freeze != expected:
        fail(
            "GUI source-freeze receipt has an invalid schema or does not bind the draft package"
        )
    allowlist_path = freeze_path.parent / freeze["allowlist"]
    assets_path = freeze_path.parent / freeze["assets_manifest"]
    inventory_path = freeze_path.parent / freeze["inventory"]
    for path, digest, label in (
        (allowlist_path, freeze["allowlist_sha256"], "allowlist"),
        (assets_path, freeze["assets_manifest_sha256"], "asset manifest"),
    ):
        if path.is_symlink() or not path.is_file() or sha(path) != digest:
            fail(f"GUI source-freeze {label} changed: {path}")
    allowlist = json.loads(allowlist_path.read_text(encoding="utf-8"))
    if allowlist != {
        "schema": "blr-blender-gui-source-allowlist-v1",
        "paths": draft["added_source_paths"],
    }:
        fail("GUI source-freeze allowlist differs from reviewed draft paths")
    assets = json.loads(assets_path.read_text(encoding="utf-8"))
    if (
        assets.get("schema") != "blr-blender-gui-assets-v1"
        or assets.get("blender_revision") != BASE
    ):
        fail("GUI source-freeze asset manifest does not match pinned Blender source")
    if (
        args.runtime_manifest
        and sha(args.runtime_manifest) != freeze["assets_manifest_sha256"]
    ):
        fail("staged runtime assets differ from the frozen GUI asset manifest")
    if inventory_path.is_symlink() or not inventory_path.is_file():
        fail("GUI source-freeze inventory is missing or unsafe")
    inventory = json.loads(inventory_path.read_text(encoding="utf-8"))
    if (
        inventory.get("schema") != "blr-source-content-inventory-v1"
        or inventory.get("head") != BASE
    ):
        fail("GUI source-freeze inventory does not match pinned Blender source")
    digest_payload = {
        key: value for key, value in inventory.items() if key != "inventory_sha256"
    }
    canonical = json.dumps(
        digest_payload, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode()
    if (
        hashlib.sha256(canonical).hexdigest() != freeze["inventory_sha256"]
        or inventory.get("inventory_sha256") != freeze["inventory_sha256"]
    ):
        fail("GUI source-freeze inventory digest does not match its receipt")
    files = inventory.get("files")
    if not isinstance(files, list):
        fail("GUI source-freeze inventory has invalid files")
    for row in files:
        if not isinstance(row, dict):
            fail("GUI source-freeze inventory has an invalid file row")
        if row.get("type") == "file":
            mode = row.get("mode")
            if (
                isinstance(mode, bool)
                or not isinstance(mode, int)
                or mode not in (0o644, 0o755)
            ):
                fail("GUI source-freeze inventory has a noncanonical regular-file mode")
    print(f"GUI_SOURCE_FREEZE_OK receipt_sha256={sha(freeze_path)}")


if __name__ == "__main__":
    main()
