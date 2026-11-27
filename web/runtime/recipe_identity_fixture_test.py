#!/usr/bin/env python3
"""Exercise production profile inventories, fingerprints, and CLI failures."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
from pathlib import Path
from shutil import copyfile

from recipe_identity import RECIPE_FILES, recipe_fingerprint


def verify(
    helper: Path, profile: str, recorded: str, root: Path
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(helper), "verify", profile, recorded, str(root)],
        capture_output=True,
        text=True,
    )


def check_build_entrypoints(runtime: Path, work: Path) -> None:
    build, sdk, cache, output = (
        work / name for name in ("build", "sdk", "cache", "output")
    )
    build.mkdir()
    cache.mkdir()
    (sdk / "upstream/emscripten/cache").mkdir(parents=True)
    (build / "Makefile").touch()
    stale = "0" * 64
    (build / "CMakeCache.txt").write_text(
        f"BLR_RUNTIME_RECIPE_FINGERPRINT_SHA256:INTERNAL={stale}\n"
    )
    build.with_suffix(".configure-receipt.json").write_text(
        json.dumps({"recipe_fingerprint_sha256": stale})
    )
    args = ["--build-dir", build, "--emsdk", sdk, "--output-dir", output, "--jobs", "1"]
    for profile, script, extra in (
        ("headless", "build-blender.sh", []),
        ("gui", "gui/build-gui.sh", ["--em-cache", cache]),
    ):
        result = subprocess.run(
            [runtime / script, *args, *extra], capture_output=True, text=True
        )
        assert result.returncode == 2, result.stderr
        assert f"{profile} recipe inputs changed after configure" in result.stderr
        assert not output.exists()


def check_cli_usage(helper: Path, runtime: Path) -> None:
    recorded = recipe_fingerprint("headless", runtime)
    malformed = (
        ("fingerprint missing arguments", ["fingerprint"]),
        (
            "fingerprint extra argument",
            ["fingerprint", "headless", str(runtime), "extra"],
        ),
        (
            "fingerprint unexpected command",
            ["unexpected", "headless", str(runtime)],
        ),
        ("verify missing arguments", ["verify"]),
        (
            "verify extra argument",
            ["verify", "headless", recorded, str(runtime), "extra"],
        ),
        (
            "verify unexpected command",
            ["unexpected", "headless", recorded, str(runtime)],
        ),
    )
    for label, arguments in malformed:
        result = subprocess.run(
            [sys.executable, str(helper), *arguments],
            capture_output=True,
            text=True,
        )
        assert result.returncode != 0, f"{label} was accepted: {result.stdout}"
        assert result.stderr.startswith(
            "usage:"
        ), f"{label} did not report usage: {result.stderr}"


def main() -> None:
    helper = Path(__file__).with_name("recipe_identity.py")
    with tempfile.TemporaryDirectory(prefix="blr-recipe-identity-") as temporary:
        root = Path(temporary)
        check_build_entrypoints(helper.parent.resolve(), root)
        for profile, files in RECIPE_FILES.items():
            for relative in files:
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                copyfile(helper.parent / relative, path)
            first = recipe_fingerprint(profile, root)
            accepted = verify(helper, profile, first, root)
            assert accepted.returncode == 0, accepted.stderr

            for relative in files:
                path = root / relative
                original = path.read_bytes()
                path.write_bytes(original + b"changed bytes\n")
                drift = verify(helper, profile, first, root)
                assert (
                    drift.returncode != 0
                ), f"{profile} accepted old fingerprint after {relative} changed"
                assert (
                    f"{profile} recipe inputs changed after configure" in drift.stderr
                )
                path.write_bytes(original)

            for relative in files:
                missing = root / relative
                missing.unlink()
                absent = verify(helper, profile, first, root)
                assert (
                    absent.returncode != 0
                ), f"{profile} accepted missing recipe input {relative}"
                assert "recipe fingerprint failed:" in absent.stderr
                copyfile(helper.parent / relative, missing)

            for malformed in ("", "0" * 63, "g" * 64):
                invalid = verify(helper, profile, malformed, root)
                assert invalid.returncode != 0
                assert "recipe fingerprint is missing or malformed" in invalid.stderr

            result = subprocess.run(
                [sys.executable, str(helper), "fingerprint", profile, str(root)],
                check=True,
                capture_output=True,
                text=True,
            )
            assert result.stdout.strip() == recipe_fingerprint(profile, root)

    bad = subprocess.run(
        [sys.executable, str(helper), "fingerprint", "unknown", "."],
        capture_output=True,
        text=True,
    )
    assert bad.returncode != 0 and "unknown runtime recipe profile" in bad.stderr
    check_cli_usage(helper, helper.parent.resolve())
    print(
        "RECIPE_IDENTITY_FIXTURES_OK "
        f"headless={len(RECIPE_FILES['headless'])} gui={len(RECIPE_FILES['gui'])}"
    )


if __name__ == "__main__":
    main()
