"""Fingerprint the project-owned implementation inputs for runtime recipes."""

from __future__ import annotations

import hashlib
import sys
from pathlib import Path

RECIPE_FILES = {
    "headless": (
        "activate-emsdk.sh",
        "blender-wasm-headless.cmake",
        "build-blender.sh",
        "configure-blender.sh",
        "path_guard.sh",
        "pins.json",
        "reconfigure-sysroot-cache.py",
        "recipe_identity.py",
        "verify-blender-preset-cache.py",
        "verify-dependencies.py",
        "verify-dependencies.sh",
        "verify-patched-source.sh",
    ),
    "gui": (
        "gui/blender-wasm-gui.cmake",
        "gui/build-gui.sh",
        "gui/configure-gui.sh",
        "gui/source-content-inventory.py",
        "gui/verify-archive-inputs.py",
        "gui/verify-gui-assets.py",
        "gui/verify-source-freeze.py",
        "gui/verify-toolchain.py",
        "path_guard.sh",
        "pins.json",
        "reconfigure-sysroot-cache.py",
        "recipe_identity.py",
        "stage-runtime-assets.py",
        "verify-blender-preset-cache.py",
        "verify-dependencies.py",
    ),
}


def recipe_fingerprint(profile: str, runtime_root: Path) -> str:
    """Hash each relative filename and file bytes in the profile's fixed order."""
    try:
        paths = RECIPE_FILES[profile]
    except KeyError as error:
        raise ValueError(f"unknown runtime recipe profile: {profile}") from error
    digest = hashlib.sha256()
    for relative in paths:
        encoded = relative.encode("utf-8")
        content = (runtime_root / relative).read_bytes()
        digest.update(len(encoded).to_bytes(8, "big"))
        digest.update(encoded)
        digest.update(len(content).to_bytes(8, "big"))
        digest.update(content)
    return digest.hexdigest()


def verify_recipe_fingerprint(profile: str, recorded: str, runtime_root: Path) -> None:
    current = recipe_fingerprint(profile, runtime_root)
    if len(recorded) != 64 or any(char not in "0123456789abcdef" for char in recorded):
        raise ValueError(f"{profile} recipe fingerprint is missing or malformed")
    if recorded != current:
        raise ValueError(f"{profile} recipe inputs changed after configure")


def main(argv: list[str]) -> int:
    if len(argv) == 3 and argv[0] == "fingerprint":
        print(recipe_fingerprint(argv[1], Path(argv[2])))
        return 0
    if len(argv) == 4 and argv[0] == "verify":
        verify_recipe_fingerprint(argv[1], argv[2], Path(argv[3]))
        return 0
    raise SystemExit(
        "usage: recipe_identity.py fingerprint {headless|gui} RUNTIME_ROOT | "
        "verify {headless|gui} SHA256 RUNTIME_ROOT"
    )


if __name__ == "__main__":
    try:
        raise SystemExit(main(sys.argv[1:]))
    except (OSError, ValueError) as error:
        raise SystemExit(f"recipe fingerprint failed: {error}") from error
