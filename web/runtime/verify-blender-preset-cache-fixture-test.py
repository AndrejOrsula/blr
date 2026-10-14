#!/usr/bin/env python3
"""Exercise successful preset matching and fail-closed cache drift handling."""

from __future__ import annotations

import importlib.util
import pathlib
import tempfile

MODULE_PATH = (
    pathlib.Path(__file__).resolve().with_name("verify-blender-preset-cache.py")
)
SPEC = importlib.util.spec_from_file_location(
    "verify_blender_preset_cache", MODULE_PATH
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
read_preset = MODULE.read_preset
verify = MODULE.verify


def main() -> int:
    runtime = pathlib.Path(__file__).resolve().parent
    preset = runtime / "blender-wasm-headless.cmake"
    with tempfile.TemporaryDirectory(prefix="blr-preset-cache-fixture-") as temp:
        build = pathlib.Path(temp) / "build"
        build.mkdir()
        values = read_preset(preset, build)
        cache = build / "CMakeCache.txt"
        cache.write_text(
            "\n".join(f"{key}:BOOL={value}" for key, value in values.items()) + "\n",
            encoding="utf-8",
        )
        if verify(preset, cache, build) != 0:
            raise SystemExit("matching CMake cache was rejected")
        cache.write_text(
            cache.read_text(encoding="utf-8").replace(
                "WITH_CYCLES:BOOL=OFF", "WITH_CYCLES:BOOL=ON"
            ),
            encoding="utf-8",
        )
        if verify(preset, cache, build) == 0:
            raise SystemExit("stale enabled feature was accepted")
    print("BLENDER_PRESET_CACHE_FIXTURE_OK matching=accept drift=reject")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
