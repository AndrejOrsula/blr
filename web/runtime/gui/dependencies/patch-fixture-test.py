#!/usr/bin/env python3
"""Apply each source transform to pristine files from the exact pinned commits."""

import argparse
import importlib.util
import subprocess
import tempfile
from pathlib import Path

DAWN_FILES = (
    "third_party/CMakeLists.txt",
    "tools/fetch_dawn_dependencies.py",
    "src/tint/utils/ice/ice.cc",
    "src/tint/utils/ice/ice.h",
)
SHADERC_FILES = ("CMakeLists.txt", "third_party/CMakeLists.txt")


def copy_head_files(source, destination, paths):
    for relative in paths:
        data = subprocess.check_output(
            ["git", "-C", str(source), "show", f"HEAD:{relative}"]
        )
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--shaderc-source", type=Path, required=True)
    parser.add_argument("--dawn-source", type=Path, required=True)
    args = parser.parse_args()
    recipe = Path(__file__).resolve().parent
    spec = importlib.util.spec_from_file_location(
        "patch_sources", recipe / "patch_sources.py"
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    with tempfile.TemporaryDirectory(
        prefix="blr-gui-shader-patch-fixture-"
    ) as temporary:
        root = Path(temporary)
        dawn = root / "dawn"
        shaderc = root / "shaderc"
        copy_head_files(args.dawn_source.resolve(strict=True), dawn, DAWN_FILES)
        copy_head_files(
            args.shaderc_source.resolve(strict=True), shaderc, SHADERC_FILES
        )
        module.transform_files(dawn, shaderc)
        combined = "\n".join(
            path.read_text(encoding="utf-8")
            for path in root.rglob("*")
            if path.is_file()
        )
        if "/" + "tmp/" in combined or "blr-browser-ui-" in combined:
            raise SystemExit(
                "patched fixture embeds an investigation-only absolute path"
            )
        shaderc_third_party = (shaderc / "third_party/CMakeLists.txt").read_text()
        checks = (
            "add_subdirectory(${DAWN_SPIRV_TOOLS_DIR}"
            in (dawn / "third_party/CMakeLists.txt").read_text(),
            "internal_compiler_error_recovery"
            in (dawn / "src/tint/utils/ice/ice.h").read_text(),
            "SPIRV-Tools-opt STATIC IMPORTED GLOBAL" in shaderc_third_party,
            shaderc_third_party.index(
                'set(SHADERC_GLSLANG_DIR "${SHADERC_THIRD_PARTY_ROOT_DIR}/glslang"'
            )
            < shaderc_third_party.index(
                'set(SHADERC_GLSLANG_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../glslang"'
            ),
            shaderc_third_party.index(
                'set(SHADERC_SPIRV_TOOLS_DIR "${SHADERC_THIRD_PARTY_ROOT_DIR}/spirv-tools"'
            )
            < shaderc_third_party.index(
                'set(SHADERC_SPIRV_TOOLS_DIR "${CMAKE_CURRENT_SOURCE_DIR}/unbuilt-spirv-tools"'
            ),
        )
        if not all(checks):
            raise SystemExit(
                "patched fixture is missing a required source/build adapter"
            )
    print(
        "GUI_SHADER_PATCH_FIXTURES_OK exact_pins=3 transforms=4 absolute_temp_paths=none"
    )


if __name__ == "__main__":
    main()
