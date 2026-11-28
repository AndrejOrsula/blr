#!/usr/bin/env python3
"""Exercise the private GUI source-freeze receipt's positive and tamper cases."""

import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

BASE = json.loads(
    (Path(__file__).resolve().parents[1] / "pins.json").read_text(encoding="utf-8")
)["blender"]["revision"]
SCRIPT = Path(__file__).with_name("verify-source-freeze.py")


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def write_json(path: Path, value) -> bytes:
    encoded = (json.dumps(value, indent=2, sort_keys=True) + "\n").encode()
    path.write_bytes(encoded)
    return encoded


def rebind_inventory(root: Path, inventory_payload, draft, freeze) -> None:
    canonical = json.dumps(
        inventory_payload, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode()
    inventory_hash = sha(canonical)
    inventory = {**inventory_payload, "inventory_sha256": inventory_hash}
    write_json(root / "source-content-inventory.json", inventory)
    draft["inventory_sha256"] = inventory_hash
    draft_bytes = write_json(root / "source-draft-receipt.json", draft)
    freeze["inventory_sha256"] = inventory_hash
    freeze["draft_receipt_sha256"] = sha(draft_bytes)
    write_json(root / "source-freeze-receipt.json", freeze)


def invoke(root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--draft-receipt",
            str(root / "source-draft-receipt.json"),
            "--freeze-receipt",
            str(root / "source-freeze-receipt.json"),
            "--patch",
            str(root / "blender-gui-draft.patch"),
            "--runtime-manifest",
            str(root / "MANIFEST.gui.json"),
        ],
        check=False,
        text=True,
        capture_output=True,
    )


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-gui-freeze-fixture-") as temporary:
        root = Path(temporary)
        patch = b"diff --git a/source.cc b/source.cc\n"
        (root / "blender-gui-draft.patch").write_bytes(patch)
        allowlist = {
            "schema": "blr-blender-gui-source-allowlist-v1",
            "paths": ["source/new.cc"],
        }
        assets = {
            "schema": "blr-blender-gui-assets-v1",
            "blender_revision": BASE,
            "added_files": [],
        }
        inventory_payload = {
            "schema": "blr-source-content-inventory-v1",
            "head": BASE,
            "files": [
                {
                    "path": "source/new.cc",
                    "status": "changed",
                    "type": "file",
                    "mode": 0o644,
                    "size": 3,
                    "sha256": sha(b"src"),
                }
            ],
            "lfs_assets": [],
        }
        inventory_hash = sha(
            json.dumps(
                inventory_payload,
                ensure_ascii=False,
                sort_keys=True,
                separators=(",", ":"),
            ).encode()
        )
        inventory = {**inventory_payload, "inventory_sha256": inventory_hash}
        allowlist_bytes = write_json(root / "source-allowlist.json", allowlist)
        assets_bytes = write_json(root / "MANIFEST.gui.json", assets)
        write_json(root / "source-content-inventory.json", inventory)
        draft = {
            "schema": "blr-runtime-gui-source-draft-v1",
            "qualification": "draft; source freeze covers supplied inputs only; browser qualification is separate",
            "blender_base_revision": BASE,
            "patch_sha256": sha(patch),
            "patch_bytes": len(patch),
            "allowlist_sha256": sha(allowlist_bytes),
            "assets_manifest_sha256": sha(assets_bytes),
            "added_source_paths": allowlist["paths"],
            "inventory_sha256": inventory_hash,
            "inventory": "source-content-inventory.json",
            "patch": "blender-gui-draft.patch",
            "source_distribution": "private build delta and selected assets only; not a complete Blender source distribution",
        }
        draft_bytes = write_json(root / "source-draft-receipt.json", draft)
        freeze = {
            "schema": "blr-runtime-gui-source-freeze-v1",
            "qualification": "source frozen for build verification; browser qualification separate",
            "blender_base_revision": BASE,
            "patch_sha256": sha(patch),
            "patch_bytes": len(patch),
            "allowlist_sha256": sha(allowlist_bytes),
            "allowlist": "source-allowlist.json",
            "assets_manifest_sha256": sha(assets_bytes),
            "assets_manifest": "MANIFEST.gui.json",
            "inventory_sha256": inventory_hash,
            "inventory": "source-content-inventory.json",
            "draft_receipt_sha256": sha(draft_bytes),
            "draft_receipt": "source-draft-receipt.json",
            "patch": "blender-gui-draft.patch",
            "source_distribution": draft["source_distribution"],
        }
        write_json(root / "source-freeze-receipt.json", freeze)
        result = invoke(root)
        if result.returncode != 0 or "GUI_SOURCE_FREEZE_OK" not in result.stdout:
            raise SystemExit(f"valid freeze package rejected: {result.stderr}")

        inventory_payload["files"][0]["mode"] = 0o664
        rebind_inventory(root, inventory_payload, draft, freeze)
        result = invoke(root)
        if result.returncode == 0:
            raise SystemExit("noncanonical regular-file mode was accepted")
        inventory_payload["files"][0]["mode"] = 0o644
        rebind_inventory(root, inventory_payload, draft, freeze)

        freeze["qualification"] = "accepted browser qualification"
        write_json(root / "source-freeze-receipt.json", freeze)
        result = invoke(root)
        if result.returncode == 0:
            raise SystemExit("arbitrary freeze qualification was accepted")

        freeze["qualification"] = (
            "source frozen for build verification; browser qualification separate"
        )
        write_json(root / "source-freeze-receipt.json", freeze)
        (root / "MANIFEST.gui.json").write_bytes(assets_bytes + b" ")
        result = invoke(root)
        if result.returncode == 0:
            raise SystemExit("tampered GUI asset manifest was accepted")
    print("GUI_SOURCE_FREEZE_FIXTURES_OK valid=1 tamper_rejections=3")


if __name__ == "__main__":
    main()
