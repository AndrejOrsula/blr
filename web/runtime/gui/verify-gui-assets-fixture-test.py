#!/usr/bin/env python3
"""Exercise required GUI keyconfig asset verification."""

import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

BASE = json.loads(
    (Path(__file__).resolve().parents[1] / "pins.json").read_text(encoding="utf-8")
)["blender"]["revision"]
SCRIPT = Path(__file__).with_name("verify-gui-assets.py")
KEYCONFIG_PATHS = (
    "scripts/presets/keyconfig/Blender.py",
    "scripts/presets/keyconfig/Blender_27x.py",
    "scripts/presets/keyconfig/Industry_Compatible.py",
    "scripts/presets/keyconfig/keymap_data/blender_default.py",
    "scripts/presets/keyconfig/keymap_data/industry_compatible_data.py",
)


def invoke(root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--runtime-assets", str(root)],
        check=False,
        text=True,
        capture_output=True,
    )


def write_manifest(path: Path, rows) -> None:
    path.write_text(
        json.dumps(
            {
                "schema": "blr-blender-gui-assets-v1",
                "blender_revision": BASE,
                "added_files": rows,
            }
        ),
        encoding="utf-8",
    )


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-gui-assets-fixture-") as temporary:
        assets = Path(temporary) / "assets"
        (assets / "root").mkdir(parents=True)
        manifest_path = assets / "MANIFEST.gui.json"
        write_manifest(manifest_path, [])
        result = invoke(assets)
        if result.returncode == 0:
            raise SystemExit("GUI stage without keyconfig presets was accepted")

        rows = []
        for index, relative in enumerate(KEYCONFIG_PATHS):
            data = f"# pinned keyconfig fixture {index}\n".encode()
            destination = assets / "root/5.2" / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(data)
            rows.append(
                {
                    "path": f"5.2/{relative}",
                    "source_path": relative,
                    "size": len(data),
                    "sha256": hashlib.sha256(data).hexdigest(),
                    "git_lfs_sha256": None,
                    "source_sha256": hashlib.sha256(data).hexdigest(),
                }
            )
        write_manifest(manifest_path, rows)
        result = invoke(assets)
        if result.returncode != 0 or "GUI_ASSET_VERIFICATION_OK" not in result.stdout:
            raise SystemExit(f"complete GUI keyconfig stage rejected: {result.stderr}")

        (assets / "root/5.2" / KEYCONFIG_PATHS[0]).unlink()
        result = invoke(assets)
        if result.returncode == 0:
            raise SystemExit("GUI stage with a missing keyconfig preset was accepted")
    print("GUI_ASSET_FIXTURES_OK complete=1 incomplete_rejections=2")


if __name__ == "__main__":
    main()
