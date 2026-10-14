#!/usr/bin/env python3
"""Exercise Blender's real build-info CMake producer without compiling Blender."""

import argparse
import subprocess
import tempfile
from pathlib import Path


def producer_block(source_root: Path) -> str:
    cmake = (source_root / "source/creator/CMakeLists.txt").read_text(encoding="utf-8")
    begin = '  set(BUILD_CFLAGS "${CMAKE_C_FLAGS}")'
    end = "  # Use `configure_file` instead of definitions"
    if cmake.count(begin) != 1 or cmake.count(end) != 1:
        raise SystemExit(
            "Blender build-info producer anchors are missing or duplicated"
        )
    start = cmake.index(begin)
    finish = cmake.index(end, start)
    return cmake[start:finish]


def run_case(
    root: Path, source_root: Path, case: str, *, selected_flag: str | None
) -> subprocess.CompletedProcess[str]:
    project = root / f"project-{case}"
    build = root / f"build-{case}"
    (project / "build_files/cmake").mkdir(parents=True)
    template = source_root / "build_files/cmake/buildinfo_static.h.in"
    (project / "build_files/cmake/buildinfo_static.h.in").write_bytes(
        template.read_bytes()
    )
    cmake = (
        "cmake_minimum_required(VERSION 3.20)\n"
        "project(BlrBuildInfoFixture NONE)\n"
        "set(BUILD_PLATFORM Wasm)\nset(BUILD_TYPE Release)\n"
        "set(PLATFORM_LINKFLAGS fixture-link-flags)\n"
        "set(WITH_COMPILER_SHORT_FILE_MACRO ON)\n"
        + producer_block(source_root)
        + '\nconfigure_file("${CMAKE_SOURCE_DIR}/build_files/cmake/buildinfo_static.h.in"\n'
        '  "${CMAKE_BINARY_DIR}/buildinfo_static.h" ESCAPE_QUOTES @ONLY)\n'
    )
    (project / "CMakeLists.txt").write_text(cmake, encoding="utf-8")
    # Keep the root in an argument with CMake's quoting syntax, including a literal quote.
    flags = root / f"flags-{case}.txt"
    shader_root = root / 'shader source "quoted"'
    escaped_shader_root = str(shader_root).replace("\\", "\\\\").replace('"', '\\"')
    flags.write_text(
        '-ffile-prefix-map="' + escaped_shader_root + '"=/blr-shader-dependencies',
        encoding="utf-8",
    )
    actual_flag = flags.read_text(encoding="utf-8")
    argv = [
        "cmake",
        "-S",
        str(project),
        "-B",
        str(build),
        f"-DCMAKE_C_FLAGS:STRING=-O2 {actual_flag}",
        f"-DCMAKE_CXX_FLAGS:STRING=-O2 {actual_flag}",
        "-DPLATFORM_CFLAGS_FMACRO_PREFIX_MAP:STRING=-fmacro-prefix-map=/build=/source",
    ]
    if selected_flag is not None:
        argv.append(f"-DBLR_SHADER_PATH_REMAP_FLAG:STRING={selected_flag}")
    return subprocess.run(argv, text=True, capture_output=True, check=False)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("source_root", type=Path)
    parser.add_argument("--expect-red", action="store_true")
    args = parser.parse_args()
    source_root = args.source_root.resolve(strict=True)
    selected_root = None
    with tempfile.TemporaryDirectory(prefix="blr-gui-buildinfo-cmake-") as tmp:
        root = Path(tmp)
        selected_root = root / 'shader source "quoted"'
        selected_root.mkdir()
        escaped_root = str(selected_root).replace("\\", "\\\\").replace('"', '\\"')
        exact_flag = f'-ffile-prefix-map="{escaped_root}"=/blr-shader-dependencies'

        if args.expect_red:
            red = run_case(root, source_root, "legacy", selected_flag=None)
            if red.returncode != 0:
                raise SystemExit(
                    "legacy producer did not configure:\n" + red.stdout + red.stderr
                )
            header = (root / "build-legacy/buildinfo_static.h").read_text(
                encoding="utf-8"
            )
            if "/blr-shader-dependencies" not in header:
                raise SystemExit(
                    "legacy producer unexpectedly removed the shader source root"
                )
            print(
                "GUI_BUILDINFO_REMAP_RED_REPRODUCED configure_exit=0 "
                "privacy_assertion=expected-fail legacy_header_contains_selected_shader_root=1"
            )
            return

        missing = run_case(root, source_root, "missing", selected_flag=None)
        if missing.returncode == 0:
            raise SystemExit(
                "build-info producer accepted a missing selected shader map"
            )
        if "missing its selected cache value" not in missing.stdout + missing.stderr:
            raise SystemExit(
                "missing-map case failed outside the expected producer guard"
            )

        wrong = run_case(
            root,
            source_root,
            "wrong",
            selected_flag=exact_flag + "-wrong",
        )
        if wrong.returncode == 0:
            raise SystemExit(
                "build-info producer accepted a mismatched selected shader map"
            )
        if "does not match BUILD_CFLAGS" not in wrong.stdout + wrong.stderr:
            raise SystemExit(
                "mismatched-map case failed outside the expected producer guard"
            )

        passed = run_case(root, source_root, "valid", selected_flag=exact_flag)
        if passed.returncode != 0:
            raise SystemExit(
                "build-info producer rejected the exact selected map:\n"
                + passed.stdout
                + passed.stderr
            )
        header = (root / "build-valid/buildinfo_static.h").read_text(encoding="utf-8")
        cache = (root / "build-valid/CMakeCache.txt").read_text(encoding="utf-8")
        for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS"):
            line = next(
                (
                    line
                    for line in cache.splitlines()
                    if line.startswith(f"{key}:STRING=")
                ),
                "",
            )
            if exact_flag not in line:
                raise SystemExit(f"CMake cache lost the selected remap in {key}")
        if str(selected_root) in header or "-ffile-prefix-map=" in header:
            raise SystemExit("generated build-info header retains a shader source map")
        if "-O2" not in header or "-fmacro-prefix-map=/build=/source" in header:
            raise SystemExit(
                "header did not preserve compiler flags and strip the existing map"
            )

    print("GUI_BUILDINFO_REMAP_FIXTURE_OK quoted_root=1 negatives=2 header_private=0")


if __name__ == "__main__":
    main()
