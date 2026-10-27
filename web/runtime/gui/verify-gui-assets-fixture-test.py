#!/usr/bin/env python3
"""Exercise GUI asset verification: the keyconfig set and the copied headless tree."""

import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

RUNTIME = Path(__file__).resolve().parents[1]
PINS = json.loads((RUNTIME / "pins.json").read_text(encoding="utf-8"))
BASE = PINS["blender"]["revision"]
SCRIPT = Path(__file__).with_name("verify-gui-assets.py")
KEYCONFIG_PATHS = (
    "scripts/presets/keyconfig/Blender.py",
    "scripts/presets/keyconfig/Blender_27x.py",
    "scripts/presets/keyconfig/Industry_Compatible.py",
    "scripts/presets/keyconfig/keymap_data/blender_default.py",
    "scripts/presets/keyconfig/keymap_data/industry_compatible_data.py",
)
# The headless tree stage-gui-assets.py copies; the studio light is also a GUI addition, as in
# the real stage, where byte-identical overlaps are recorded in both manifests.
OVERLAP = "5.2/datafiles/studiolights/studio/basic.sl"
HEADLESS = {
    "5.2/COPYING": b"fixture licence\n",
    OVERLAP: b"fixture studio light\n",
    "lib/python3.13/os.py": b"# fixture stdlib module\n",
}


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def headless_manifest(files: dict[str, bytes]) -> bytes:
    """Return the canonical bytes stage-runtime-assets.py writes as the headless MANIFEST.json."""
    rows = [
        {"path": name, "bytes": len(data), "sha256": sha(data)}
        for name, data in sorted(files.items())
    ]
    embed = PINS["runtime_assets"]["embed"]
    return (json.dumps({"embed": embed, "files": rows}, indent=2) + "\n").encode()


def write_pins(config: Path, files: dict[str, bytes]) -> tuple[Path, Path]:
    """Write a lock and pins pair binding the fixture headless tree, as the repository pins do."""
    config.mkdir(parents=True)
    lock = config / "runtime-assets.lock.tsv"
    lock.write_text(
        "path\tbytes\tsha256\n"
        + "".join(
            f"{name}\t{len(data)}\t{sha(data)}\n"
            for name, data in sorted(files.items())
        ),
        encoding="utf-8",
    )
    pins = json.loads(json.dumps(PINS))
    pins["runtime_assets"]["manifest_sha256"] = sha(headless_manifest(files))
    pins["runtime_assets"]["lock_sha256"] = sha(lock.read_bytes())
    pins_path = config / "pins.json"
    pins_path.write_text(json.dumps(pins, indent=2) + "\n", encoding="utf-8")
    return pins_path, lock


def write_manifest(assets: Path, rows, files: dict[str, bytes], **overrides) -> None:
    payload = {
        "schema": "blr-blender-gui-assets-v1",
        "blender_revision": BASE,
        "headless_manifest_sha256": sha(headless_manifest(files)),
        "lfs_fetch_receipt_sha256": sha(b"fixture LFS receipt\n"),
        "headless_file_count": len(files),
        "added_files": rows,
    }
    payload.update(overrides)
    (assets / "MANIFEST.gui.json").write_text(
        json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )


def gui_row(path: str, source_path: str, data: bytes) -> dict:
    return {
        "path": path,
        "source_path": source_path,
        "size": len(data),
        "sha256": sha(data),
        "git_lfs_sha256": None,
        "source_sha256": sha(data),
    }


def build_stage(assets: Path, files: dict[str, bytes] = HEADLESS) -> list[dict]:
    """Stage the headless copy plus the GUI additions the way stage-gui-assets.py lays them out."""
    root = assets / "root"
    root.mkdir(parents=True)
    for name, data in files.items():
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
    rows = [
        gui_row(
            OVERLAP, "release/datafiles/studiolights/studio/basic.sl", files[OVERLAP]
        )
    ]
    for index, relative in enumerate(KEYCONFIG_PATHS):
        data = f"# pinned keyconfig fixture {index}\n".encode()
        destination = root / "5.2" / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes(data)
        rows.append(gui_row(f"5.2/{relative}", relative, data))
    rows.sort(key=lambda row: row["path"])
    write_manifest(assets, rows, files)
    return rows


def invoke(assets: Path, pins: Path, lock: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            sys.executable,
            "-I",
            "-B",
            str(SCRIPT),
            "--runtime-assets",
            str(assets),
            "--pins",
            str(pins),
            "--lock",
            str(lock),
        ],
        check=False,
        text=True,
        capture_output=True,
    )


def main() -> None:
    accepted = rejected = 0
    with tempfile.TemporaryDirectory(prefix="blr-gui-assets-fixture-") as temporary:
        base = Path(temporary)
        pins, lock = write_pins(base / "config", HEADLESS)
        count = 0

        def stage() -> Path:
            nonlocal count
            count += 1
            assets = base / f"assets-{count}"
            build_stage(assets)
            return assets

        def expect_rejected(label: str, assets: Path, needle: str) -> None:
            nonlocal rejected
            result = invoke(assets, pins, lock)
            if result.returncode == 0 or needle not in result.stderr:
                raise SystemExit(
                    f"{label} was not rejected for {needle!r}: "
                    f"exit={result.returncode} stdout={result.stdout!r} stderr={result.stderr!r}"
                )
            rejected += 1

        empty = base / "assets-empty"
        (empty / "root").mkdir(parents=True)
        write_manifest(empty, [], HEADLESS)
        expect_rejected(
            "GUI stage without keyconfig presets",
            empty,
            "lack required keyconfig source files",
        )

        assets = stage()
        result = invoke(assets, pins, lock)
        if result.returncode != 0 or "GUI_ASSET_VERIFICATION_OK" not in result.stdout:
            raise SystemExit(f"complete GUI stage rejected: {result.stderr}")
        if f"headless={len(HEADLESS)}" not in result.stdout:
            raise SystemExit(
                f"GUI verifier did not report the headless tree: {result.stdout}"
            )
        accepted += 1

        assets = stage()
        changed = assets / "root/lib/python3.13/os.py"
        changed.write_bytes(changed.read_bytes().replace(b"stdlib", b"STDLIB"))
        expect_rejected(
            "GUI stage with a changed copied headless file",
            assets,
            "copied headless runtime asset differs",
        )

        assets = stage()
        (assets / "root/5.2/COPYING").unlink()
        expect_rejected(
            "GUI stage missing a copied headless file",
            assets,
            "missing=['5.2/COPYING']",
        )

        assets = stage()
        (assets / "root/lib/python3.13/injected.py").write_bytes(b"import os\n")
        expect_rejected(
            "GUI stage with an unrecorded file",
            assets,
            "extra=['lib/python3.13/injected.py']",
        )

        assets = stage()
        changed_overlap = b"other studio light\n"
        (assets / "root" / OVERLAP).write_bytes(changed_overlap)
        rows = json.loads((assets / "MANIFEST.gui.json").read_text(encoding="utf-8"))
        for row in rows["added_files"]:
            if row["path"] == OVERLAP:
                row.update(gui_row(OVERLAP, row["source_path"], changed_overlap))
        write_manifest(assets, rows["added_files"], HEADLESS)
        expect_rejected(
            "GUI addition replacing a headless file",
            assets,
            "GUI addition differs from the headless asset it overlays",
        )

        assets = stage()
        rows = json.loads((assets / "MANIFEST.gui.json").read_text(encoding="utf-8"))
        write_manifest(
            assets,
            rows["added_files"],
            HEADLESS,
            headless_manifest_sha256=sha(b"other"),
        )
        expect_rejected(
            "GUI stage built on another headless manifest",
            assets,
            "staged from a different headless manifest",
        )

        assets = stage()
        rows = json.loads((assets / "MANIFEST.gui.json").read_text(encoding="utf-8"))
        write_manifest(
            assets,
            rows["added_files"],
            HEADLESS,
            headless_file_count=len(HEADLESS) + 1,
        )
        expect_rejected(
            "GUI stage with a wrong headless file count", assets, "headless file count"
        )

        assets = stage()
        stale = dict(HEADLESS, **{"5.2/COPYING": b"older licence\n"})
        stale_pins, _ = write_pins(base / "stale-config", stale)
        result = invoke(assets, stale_pins, lock)
        if result.returncode == 0 or "lock SHA-256" not in result.stderr:
            raise SystemExit(
                f"headless lock unbound by pins was accepted: {result.stderr}"
            )
        rejected += 1

        assets = stage()
        (assets / "root/5.2" / KEYCONFIG_PATHS[0]).unlink()
        expect_rejected(
            "GUI stage with a missing keyconfig preset",
            assets,
            "GUI runtime asset differs from its manifest",
        )
    print(f"GUI_ASSET_FIXTURES_OK accepted={accepted} rejected={rejected}")


if __name__ == "__main__":
    main()
