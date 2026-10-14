#!/usr/bin/env python3
"""Check that Tint-style assertion macros use the stable mapped __FILE__ path."""

import argparse
import json
import os
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from write_build_receipts import effective_tint_cmake_flags


def run(command, *, cwd=None):
    result = subprocess.run(command, cwd=cwd, text=True, capture_output=True)
    if result.returncode:
        raise SystemExit(
            f"command failed ({result.returncode}): {command!r}\n{result.stdout}{result.stderr}"
        )
    return result


def shell_function_output(script, name, variable, value):
    function_bodies = []
    if "cmake_quote_path() {" in script:
        start = script.index("cmake_quote_path() {")
        end = script.index("\n}", start) + 2
        function_bodies.append(script[start:end])
    start = script.index(f"{name}() {{")
    end = script.index("\n}", start) + 2
    function_bodies.append(script[start:end])
    invocation = f'{name} "$1"' if name == "cmake_quote_path" else name
    command = f'{variable}="$1"\n' + "\n".join(function_bodies) + f"\n{invocation}"
    return run(["bash", "-c", command, "path-remap-fixture", value]).stdout.strip()


def extract_python_guard(script, marker):
    start = script.index(marker) + len(marker)
    end = script.index("\nPY", start)
    return script[start:end]


def guard_case(
    configure_guard,
    build_guard,
    root,
    *,
    c_flags=True,
    cxx_flags=True,
    generated_c=True,
    generated_cxx=True,
    generated_c_map=True,
    generated_cxx_map=True,
    malformed=False,
    create_empty_flags=False,
    empty_cxx_flags=False,
    include_selected_map=True,
    selected_map_matches=True,
    header_contains_private_path=False,
):
    with tempfile.TemporaryDirectory(prefix="blr-gui-flags-guard-") as temporary:
        build = Path(temporary) / "build with spaces"
        gpu = build / "source/blender/gpu/CMakeFiles/bf_gpu.dir"
        gpu.mkdir(parents=True)
        escaped = str(root).replace("\\", "\\\\").replace('"', '\\"')
        mapping = f'-ffile-prefix-map="{escaped}"=/blr-shader-dependencies'
        cache = build / "CMakeCache.txt"
        cache.write_text(
            "CMAKE_C_FLAGS:STRING=-O2 -pthread -msimd128 "
            + (mapping if c_flags else "")
            + "\nCMAKE_CXX_FLAGS:STRING=-O2 -pthread -msimd128 "
            + (mapping if cxx_flags else "")
            + "\n",
            encoding="utf-8",
        )
        if include_selected_map:
            selected_map = mapping if selected_map_matches else mapping + "-wrong"
            with cache.open("a", encoding="utf-8") as stream:
                stream.write(f"BLR_SHADER_PATH_REMAP_FLAG:STRING={selected_map}\n")
        header_path = build / "source/creator/buildinfo_static.h"
        header_path.parent.mkdir(parents=True)
        private_path = str(root) if header_contains_private_path else ""
        header_path.write_text(
            '#define BUILD_CFLAGS "-O2 -pthread --use-port=emdawnwebgpu '
            + private_path
            + '"\n#define BUILD_CXXFLAGS "-O2 -pthread --use-port=emdawnwebgpu '
            + private_path
            + '"\n',
            encoding="utf-8",
        )
        flags_make = gpu / "flags.make"
        if generated_c or generated_cxx or create_empty_flags:
            lines = []
            if generated_c:
                lines.append("C_FLAGS = " + (mapping if generated_c_map else "-O2"))
            if generated_cxx:
                generated_mapping = (
                    "" if empty_cxx_flags else mapping if generated_cxx_map else "-O2"
                )
                if malformed:
                    generated_mapping = '-ffile-prefix-map="unterminated'
                lines.append("CXX_FLAGS = " + generated_mapping)
            flags_make.write_text("\n".join(lines) + "\n", encoding="utf-8")
        receipt = Path(temporary) / "configure-receipt.json"
        receipt.write_text(
            json.dumps({"dependencies_root_path": str(root)}), encoding="utf-8"
        )
        for label, source, args in (
            ("configure", configure_guard, [str(build), str(root)]),
            ("build", build_guard, [str(build), str(receipt)]),
        ):
            result = subprocess.run(
                [sys.executable, "-", *args],
                input=source,
                text=True,
                capture_output=True,
            )
            valid = (
                c_flags
                and cxx_flags
                and generated_cxx
                and not malformed
                and not empty_cxx_flags
            )
            if label == "configure":
                valid = (
                    valid
                    and include_selected_map
                    and selected_map_matches
                    and not header_contains_private_path
                )
            if generated_c and not generated_c_map:
                valid = False
            if generated_cxx and not generated_cxx_map:
                valid = False
            if result.returncode == 0 and not valid:
                raise SystemExit(
                    f"{label} guard accepted invalid flags: {result.stdout}{result.stderr}"
                )
            if result.returncode != 0 and valid:
                raise SystemExit(
                    f"{label} guard rejected valid flags: {result.stdout}{result.stderr}"
                )


def check_gui_flag_guards(current_build_dir=None):
    recipe = Path(__file__).resolve().parent
    gui = recipe.parent
    configure_script = (gui / "configure-gui.sh").read_text(encoding="utf-8")
    build_script = (gui / "build-gui.sh").read_text(encoding="utf-8")
    configure_guard = extract_python_guard(
        configure_script,
        'python3 - "$build_dir" "$dependencies_root" <<\'PY\'\n',
    )
    build_guard = extract_python_guard(
        build_script,
        'python3 - "$build_dir" "$configure_receipt" <<\'PY\'\n',
    )
    if current_build_dir:
        current_build_dir = Path(current_build_dir)
        flags_make = (
            current_build_dir / "source/blender/gpu/CMakeFiles/bf_gpu.dir/flags.make"
        )
        cxx = next(
            line.partition("=")[2]
            for line in flags_make.read_text(encoding="utf-8").splitlines()
            if line.startswith("CXX_FLAGS =")
        )
        token = next(
            token
            for token in shlex.split(cxx)
            if token.startswith("-ffile-prefix-map=")
        )
        current_root = token.removeprefix("-ffile-prefix-map=").split(
            "=/blr-shader-dependencies", 1
        )[0]
        with tempfile.TemporaryDirectory(
            prefix="blr-gui-current-configure-receipt-"
        ) as temporary:
            receipt = Path(temporary) / "configure-receipt.json"
            receipt.write_text(
                json.dumps({"dependencies_root_path": current_root}), encoding="utf-8"
            )
            for label, source, args in (
                ("configure", configure_guard, [str(current_build_dir), current_root]),
                ("build", build_guard, [str(current_build_dir), str(receipt)]),
            ):
                result = subprocess.run(
                    [sys.executable, "-", *args],
                    input=source,
                    text=True,
                    capture_output=True,
                )
                if result.returncode:
                    raise SystemExit(
                        f"{label} guard rejected actual CXX-only bf_gpu flags: "
                        f"{result.stdout}{result.stderr}"
                    )
    with tempfile.TemporaryDirectory(prefix="blr-private-shader-root-") as temporary:
        root = Path(temporary) / 'private shader root "quoted" \\ sdk'
        root.mkdir()
        guard_case(configure_guard, build_guard, root)
        guard_case(configure_guard, build_guard, root, generated_c=False)
        for kwargs in (
            {"c_flags": False},
            {"cxx_flags": False},
            {"generated_cxx": False},
            {"generated_c_map": False},
            {"generated_cxx_map": False},
            {"generated_c": False, "empty_cxx_flags": True},
            {"malformed": True},
            {"generated_c": False, "generated_cxx": False, "create_empty_flags": True},
            {"generated_c": False, "generated_cxx": False},
            {"include_selected_map": False},
            {"selected_map_matches": False},
            {"header_contains_private_path": True},
        ):
            guard_case(configure_guard, build_guard, root, **kwargs)
    print("GUI_BF_GPU_FLAGS_GUARD_FIXTURE_OK cxx_only=accepted invalid_cases=rejected")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", default=os.environ.get("CXX", "em++"))
    parser.add_argument("--node", default="node")
    parser.add_argument("--cmake", default="cmake")
    parser.add_argument("--toolchain-file")
    parser.add_argument("--guard-only", action="store_true")
    parser.add_argument("--current-build-dir", type=Path)
    args = parser.parse_args()

    if args.guard_only:
        check_gui_flag_guards(args.current_build_dir)
        return

    recipe = Path(__file__).resolve().parent
    gui = recipe.parent
    emsdk = os.environ.get("EMSDK")
    toolchain = args.toolchain_file or (
        str(Path(emsdk) / "upstream/emscripten/cmake/Modules/Platform/Emscripten.cmake")
        if emsdk
        else None
    )
    if not toolchain or not Path(toolchain).is_file():
        raise SystemExit(
            "pass --toolchain-file or source the pinned Emscripten SDK environment"
        )
    build_script = (recipe / "build.sh").read_text(encoding="utf-8")
    configure_script = (gui / "configure-gui.sh").read_text(encoding="utf-8")
    build_gui_script = (gui / "build-gui.sh").read_text(encoding="utf-8")
    if (
        'TINT_PATH_REMAP_FLAG="$(dependency_path_remap_flag)"' not in build_script
        or build_script.count("$TINT_PATH_REMAP_FLAG") != 2
        or build_script.count("$(cmake_quote_path ") != 6
    ):
        raise SystemExit("Tint C and C++ flags must both map the dependency root")
    if (
        'SHADER_PATH_REMAP_FLAG="$(shader_path_remap_flag)"' not in configure_script
        or "-ffile-prefix-map={dependencies}" not in build_gui_script
    ):
        raise SystemExit(
            "GUI configure/build must retain the shader dependency-root remap"
        )
    for script_name, script in (
        ("configure", configure_script),
        ("build", build_gui_script),
    ):
        for marker in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS", "bf_gpu.dir/flags.make"):
            if marker not in script:
                raise SystemExit(f"GUI {script_name} guard does not verify {marker}")

    with tempfile.TemporaryDirectory(prefix="blr-shader-private-root-") as temporary:
        root = Path(temporary) / 'private sdk "quoted" \\ root' / "source"
        root.mkdir(parents=True)
        header = root / "tint_assert.h"
        header.write_text(
            "#ifdef __cplusplus\n#include <cstdio>\n"
            "#define TINT_ASSERT(condition) do { if (!(condition)) std::puts(__FILE__); } while (false)\n"
            "inline void tint_assertion() { TINT_ASSERT(false); }\n"
            "#else\n#include <stdio.h>\n"
            "#define TINT_ASSERT(condition) do { if (!(condition)) puts(__FILE__); } while (0)\n"
            "static inline void tint_assertion(void) { TINT_ASSERT(0); }\n"
            "#endif\n",
            encoding="utf-8",
        )
        escaped_root = str(root).replace("\\", "\\\\").replace('"', '\\"')
        expected_flag = f'-ffile-prefix-map="{escaped_root}"=/blr-shader-dependencies'
        producer_flag = shell_function_output(
            build_script, "dependency_path_remap_flag", "ROOT", str(root)
        )
        consumer_flag = shell_function_output(
            configure_script, "shader_path_remap_flag", "dependencies_root", str(root)
        )
        if producer_flag != expected_flag or consumer_flag != expected_flag:
            raise SystemExit(
                f"producer/consumer CMake map quoting differs: {producer_flag!r}, {consumer_flag!r}"
            )
        quoted_include = shell_function_output(
            build_script, "cmake_quote_path", "unused", str(root)
        )
        source = Path(temporary) / "assertion-probe.cc"
        source.write_text(
            '#include "tint_assert.h"\n' "int main() { tint_assertion(); }\n",
            encoding="utf-8",
        )

        def compile_and_run(output, *flags):
            js = output.with_suffix(".js")
            run(
                [
                    args.compiler,
                    "-std=c++20",
                    "-sEXIT_RUNTIME=1",
                    f"-I{root}",
                    *flags,
                    str(source),
                    "-o",
                    str(js),
                ]
            )
            return run([args.node, str(js)]).stdout.strip()

        leaked = compile_and_run(Path(temporary) / "unmapped", "-O0")
        if str(root) not in leaked or not leaked.endswith("/tint_assert.h"):
            raise SystemExit(
                f"red probe did not expose its private header root: {leaked}"
            )
        mapped = compile_and_run(
            Path(temporary) / "mapped",
            "-O0",
            f"-ffile-prefix-map={root}=/blr-shader-dependencies",
        )
        expected = "/blr-shader-dependencies/tint_assert.h"
        if mapped != expected or str(root) in mapped:
            raise SystemExit(
                f"green probe did not emit the stable __FILE__ prefix: {mapped}"
            )

        cmake_source = Path(temporary) / "cmake-project"
        cmake_source.mkdir()
        cmake_source.joinpath("assertion-probe.cc").write_text(
            source.read_text(encoding="utf-8"), encoding="utf-8"
        )
        cmake_source.joinpath("CMakeLists.txt").write_text(
            "cmake_minimum_required(VERSION 3.16)\n"
            "project(path_remap_fixture LANGUAGES C CXX)\n"
            "add_executable(assertion-probe assertion-probe.cc)\n"
            "add_executable(assertion-probe-c assertion-probe.c)\n",
            encoding="utf-8",
        )
        cmake_source.joinpath("assertion-probe.c").write_text(
            '#include "tint_assert.h"\nint main(void) { tint_assertion(); }\n',
            encoding="utf-8",
        )
        cmake_include = f"-I{quoted_include}"
        cmake_build = Path(temporary) / "cmake-build"
        run(
            [
                args.cmake,
                "-S",
                str(cmake_source),
                "-B",
                str(cmake_build),
                f"-DCMAKE_TOOLCHAIN_FILE={toolchain}",
                f"-DCMAKE_C_FLAGS=-O0 -pthread -msimd128 {cmake_include} {producer_flag}",
                f"-DCMAKE_CXX_FLAGS=-O0 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti {cmake_include} {consumer_flag}",
                "-DCMAKE_EXECUTABLE_SUFFIX=.js",
            ]
        )
        c_flags_file = cmake_build / "CMakeFiles/assertion-probe-c.dir/flags.make"
        cxx_flags_file = cmake_build / "CMakeFiles/assertion-probe.dir/flags.make"
        c_flags = next(
            line.partition("=")[2]
            for line in c_flags_file.read_text(encoding="utf-8").splitlines()
            if line.startswith("C_FLAGS =")
        )
        cxx_flags = next(
            line.partition("=")[2]
            for line in cxx_flags_file.read_text(encoding="utf-8").splitlines()
            if line.startswith("CXX_FLAGS =")
        )
        make_flags = {
            "C_FLAGS": shlex.split(c_flags),
            "CXX_FLAGS": shlex.split(cxx_flags),
        }
        expected_map = f"-ffile-prefix-map={root}=/blr-shader-dependencies"
        if any(expected_map not in make_flags[key] for key in ("C_FLAGS", "CXX_FLAGS")):
            raise SystemExit(
                f"CMake did not parse both quoted path remaps as compiler flags: {make_flags}"
            )
        effective_tint_cmake_flags(cmake_build / "CMakeCache.txt", root)
        run([args.cmake, "--build", str(cmake_build), "--parallel", "1", "--verbose"])
        cmake_js = cmake_build / "assertion-probe.js"
        cmake_c_js = cmake_build / "assertion-probe-c.js"
        if not cmake_js.is_file() or not cmake_c_js.is_file():
            raise SystemExit(
                "CMake remap probe did not produce the expected Emscripten JavaScript"
            )
        cmake_output = run([args.node, str(cmake_js)]).stdout.strip()
        cmake_c_output = run([args.node, str(cmake_c_js)]).stdout.strip()
        if cmake_output != expected or cmake_c_output != expected:
            raise SystemExit(
                f"CMake-parsed remap probe retained a private path: C++={cmake_output} C={cmake_c_output}"
            )
        print(
            f"GUI_PATH_REMAP_FIXTURE_OK red={leaked} argv={mapped} "
            f"cmake_cxx={cmake_output} cmake_c={cmake_c_output}"
        )


if __name__ == "__main__":
    main()
