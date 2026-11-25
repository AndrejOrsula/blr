#!/usr/bin/env python3
"""Apply each source transform to pristine files from the exact pinned commits."""

import argparse
import ast
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

DAWN_FILES = (
    "third_party/CMakeLists.txt",
    "tools/fetch_dawn_dependencies.py",
    "src/tint/utils/ice/ice.cc",
    "src/tint/utils/ice/ice.h",
)
SHADERC_FILES = ("CMakeLists.txt", "third_party/CMakeLists.txt")


# A caller inside git (a hook) may export an absolute GIT_DIR and GIT_INDEX_FILE; the source
# and self-test repositories must never resolve to the caller's repository.
for _variable in subprocess.run(
    ["git", "rev-parse", "--local-env-vars"], check=True, capture_output=True, text=True
).stdout.split():
    os.environ.pop(_variable, None)

# Fixture Git must not inherit caller or system configuration (hooks, signing, templates, etc.).
os.environ["GIT_CONFIG_GLOBAL"] = os.devnull
os.environ["GIT_CONFIG_NOSYSTEM"] = "1"


def require_pinned_head(source, revision, name):
    head = subprocess.check_output(
        ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
    ).strip()
    if head != revision:
        raise SystemExit(
            f"{name} source HEAD is not the pinned revision: {head} != {revision}"
        )


def copy_head_files(source, destination, paths):
    for relative in paths:
        data = subprocess.check_output(
            ["git", "-C", str(source), "show", f"HEAD:{relative}"]
        )
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)


def self_test():
    """Offline check: a source whose HEAD is not the pinned revision is refused."""
    with tempfile.TemporaryDirectory(prefix="blr-gui-patch-pin-guard-") as temporary:
        root = Path(temporary)
        sources = {}
        for name in ("dawn", "shaderc"):
            source = root / name
            source.mkdir()
            git = [
                "git",
                "-C",
                str(source),
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
            ]
            subprocess.run([*git, "init", "-q"], check=True)
            (source / "README").write_text(name, encoding="utf-8")
            subprocess.run([*git, "add", "README"], check=True)
            subprocess.run([*git, "commit", "-q", "-m", name], check=True)
            sources[name] = source
        heads = {
            name: subprocess.check_output(
                ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
            ).strip()
            for name, source in sources.items()
        }
        cases = (
            ("0" * 40, "0" * 40, "dawn_tint"),
            (heads["dawn"], "0" * 40, "shaderc"),
        )
        for dawn_revision, shaderc_revision, refused in cases:
            pins = root / "pins.json"
            pins.write_text(
                json.dumps(
                    {
                        "dawn_tint": {"revision": dawn_revision},
                        "shaderc": {"revision": shaderc_revision},
                    }
                ),
                encoding="utf-8",
            )
            result = subprocess.run(
                [
                    sys.executable,
                    str(Path(__file__).resolve()),
                    "--pins",
                    str(pins),
                    "--dawn-source",
                    str(sources["dawn"]),
                    "--shaderc-source",
                    str(sources["shaderc"]),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            if (
                result.returncode == 0
                or "GUI_SHADER_PATCH_FIXTURES_OK" in result.stdout
            ):
                raise SystemExit(f"unpinned sources were accepted: {result.stdout}")
            if f"{refused} source HEAD is not the pinned revision" not in result.stderr:
                raise SystemExit(f"unexpected refusal: {result.stderr}")
    print("GUI_SHADER_PATCH_PIN_GUARD_OK")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--pins", type=Path)
    parser.add_argument("--shaderc-source", type=Path)
    parser.add_argument("--dawn-source", type=Path)
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    if args.shaderc_source is None or args.dawn_source is None:
        parser.error("--shaderc-source and --dawn-source are required")
    recipe = Path(__file__).resolve().parent
    spec = importlib.util.spec_from_file_location(
        "patch_sources", recipe / "patch_sources.py"
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    pins_path = args.pins or recipe / "pins.json"
    pins = json.loads(pins_path.read_text(encoding="utf-8"))
    dawn_source = args.dawn_source.resolve(strict=True)
    shaderc_source = args.shaderc_source.resolve(strict=True)
    require_pinned_head(dawn_source, pins["dawn_tint"]["revision"], "dawn_tint")
    require_pinned_head(shaderc_source, pins["shaderc"]["revision"], "shaderc")
    with tempfile.TemporaryDirectory(
        prefix="blr-gui-shader-patch-fixture-"
    ) as temporary:
        root = Path(temporary)
        dawn = root / "dawn"
        shaderc = root / "shaderc"
        copy_head_files(dawn_source, dawn, DAWN_FILES)
        copy_head_files(shaderc_source, shaderc, SHADERC_FILES)
        module.transform_files(dawn, shaderc)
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
        dawn_cmake = (dawn / "third_party/CMakeLists.txt").read_text()
        fetch_source = (dawn / "tools/fetch_dawn_dependencies.py").read_text()
        fetch_start = fetch_source.index("    required_submodules = [\n")
        fetch_end = fetch_source.index("    ]", fetch_start) + len("    ]")
        fetched = ast.literal_eval(
            fetch_source[fetch_start:fetch_end].split("=", 1)[1].strip()
        )
        ice_cc = (dawn / "src/tint/utils/ice/ice.cc").read_text()
        ice_h = (dawn / "src/tint/utils/ice/ice.h").read_text()
        shaderc_third_party = (shaderc / "third_party/CMakeLists.txt").read_text()
        checks = (
            fetched == module.DAWN_MINIMAL,
            dawn_cmake.index("add_subdirectory(${DAWN_SPIRV_TOOLS_DIR}")
            < dawn_cmake.index("    return()", dawn_cmake.index("if (EMSCRIPTEN)")),
            dawn_cmake.count(
                "target_compile_options(SPIRV-Tools-opt PRIVATE -fno-rtti)"
            )
            == 1,
            "std::longjmp(*target, 1);" in ice_cc,
            ice_cc.index("std::longjmp(*target, 1);")
            < ice_cc.index("debugger::Break();"),
            "extern std::jmp_buf* internal_compiler_error_recovery;" in ice_h,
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
    transformed = len(DAWN_FILES) + len(SHADERC_FILES)
    print(
        "GUI_SHADER_PATCH_FIXTURES_OK exact_pins=2 "
        f"transformed_files={transformed} absolute_temp_paths=none"
    )


if __name__ == "__main__":
    main()
