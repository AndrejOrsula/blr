#!/usr/bin/env python3
"""Apply reviewed Dawn/Tint and unified-shaderc edits with exact source anchors."""
import argparse
import ast
import json
import subprocess
from pathlib import Path

DAWN_REQUIRED = [
    "third_party/abseil-cpp",
    "third_party/directx-shader-compiler/src",
    "third_party/directx-headers/src",
    "third_party/glfw3/src",
    "third_party/jinja2",
    "third_party/EGL-Registry/src",
    "third_party/OpenGL-Registry/src",
    "third_party/libprotobuf-mutator/src",
    "third_party/protobuf",
    "third_party/markupsafe",
    "third_party/glslang/src",
    "third_party/google_benchmark/src",
    "third_party/googletest",
    "third_party/spirv-headers/src",
    "third_party/spirv-tools/src",
    "third_party/vulkan-headers/src",
    "third_party/vulkan-loader/src",
    "third_party/vulkan-utility-libraries/src",
    "third_party/webgpu-headers/src",
]
DAWN_MINIMAL = [
    "third_party/abseil-cpp",
    "third_party/spirv-headers/src",
    "third_party/spirv-tools/src",
]


def one_replace(text, old, new, label):
    count = text.count(old)
    if count != 1:
        if count == 0 and new in text:
            return text
        raise SystemExit(f"source anchor count for {label}: expected 1, found {count}")
    return text.replace(old, new, 1)


def transform_dawn_cmake(text):
    adapter = """    # Keep SPIRV-Tools in the same Emscripten CMake context as Tint. Tint's
    # SPIR-V reader links SPIRV-Tools-opt and must share its ABI flags.
    set(ENABLE_RTTI ${DAWN_ENABLE_RTTI} CACHE BOOL "" FORCE)
    set(SPIRV_SKIP_TESTS ON CACHE BOOL "Controls whether SPIR-V tests are run" FORCE)
    set(SPIRV_SKIP_EXECUTABLES ON CACHE BOOL "" FORCE)
    set(SKIP_SPIRV_TOOLS_INSTALL ON CACHE BOOL "" FORCE)
    set(SPIRV_WERROR OFF CACHE BOOL OFF FORCE)
    if (TINT_BUILD_SPV_READER OR TINT_BUILD_SPV_WRITER)
        set(SPIRV_HEADERS_SKIP_EXAMPLES ON CACHE BOOL "" FORCE)
        set(SPIRV_HEADERS_SKIP_INSTALL ON CACHE BOOL "" FORCE)
        add_subdirectory(${DAWN_SPIRV_HEADERS_DIR} "${CMAKE_CURRENT_BINARY_DIR}/spirv-headers")
        add_subdirectory(${DAWN_SPIRV_TOOLS_DIR} "${CMAKE_CURRENT_BINARY_DIR}/spirv-tools" EXCLUDE_FROM_ALL)
        # Tint targets use -fno-rtti. SPIRV-Tools-opt defaults to RTTI even when
        # ENABLE_RTTI is OFF, which mismatches its virtual passes at wasm call_indirect.
        target_compile_options(SPIRV-Tools-opt PRIVATE -fno-rtti)
    endif()
"""
    if adapter.rstrip() in text:
        return text
    old = """if (EMSCRIPTEN)
    return()
endif()

# Force ENABLE_RTTI in spirv-tools and glslang."""
    new = (
        "if (EMSCRIPTEN)\n"
        + adapter
        + """    return()
endif()

# Force ENABLE_RTTI in spirv-tools and glslang."""
    )
    return one_replace(text, old, new, "Dawn Emscripten SPIRV-Tools block")


def transform_dawn_fetch(text):
    start = text.find("    required_submodules = [\n")
    if start < 0:
        raise SystemExit("Dawn fetch helper required_submodules block missing")
    end = text.find("    ]", start)
    if end < 0:
        raise SystemExit("Dawn fetch helper required_submodules block is incomplete")
    end += len("    ]")
    block = text[start:end]
    values = ast.literal_eval(block.split("=", 1)[1].strip())
    if values == DAWN_MINIMAL:
        return text
    if values != DAWN_REQUIRED:
        raise SystemExit(
            "Dawn fetch helper dependency list differs from inspected upstream source"
        )
    replacement = (
        "    required_submodules = [\n"
        + "".join(f"        {value!r},\n" for value in DAWN_MINIMAL)
        + "    ]"
    )
    return text[:start] + replacement + text[end:]


def transform_ice_cc(text):
    declaration = "// Host-armed recovery point for ICEs (see ice.h). Default: trap as before.\nstd::jmp_buf* internal_compiler_error_recovery = nullptr;\n\n"
    if "internal_compiler_error_recovery" in text:
        if declaration not in text or "std::longjmp(*target, 1);" not in text:
            raise SystemExit(
                "partially or unexpectedly patched Tint ICE implementation"
            )
        return text
    text = one_replace(
        text,
        "namespace tint {\n\n",
        "namespace tint {\n\n" + declaration,
        "Tint ICE namespace",
    )
    recovery = """    // If the host armed a recovery point, longjmp out instead of trapping so a
    // single unsupported shader fails gracefully rather than killing the module.
    if (internal_compiler_error_recovery) {
        std::jmp_buf* target = internal_compiler_error_recovery;
        internal_compiler_error_recovery = nullptr;
        std::longjmp(*target, 1);
    }

"""
    return one_replace(
        text,
        "    debugger::Break();\n",
        recovery + "    debugger::Break();\n",
        "Tint ICE debugger break",
    )


def transform_ice_h(text):
    declaration = """/// Host-armed recovery point for Tint internal compiler errors. Tint is built
/// -fno-exceptions and its ICE handler normally traps the whole (wasm) module.
/// When this points at a setjmp buffer, the ICE destructor longjmps there
/// instead, so a single bad shader fails gracefully rather than aborting the
/// render. Set/cleared by the host around a Tint call; nullptr = default trap.
extern std::jmp_buf* internal_compiler_error_recovery;

"""
    if "#include <csetjmp>\n" in text and declaration in text:
        return text
    if "#include <csetjmp>" in text or "internal_compiler_error_recovery" in text:
        raise SystemExit("partially or unexpectedly patched Tint ICE header")
    text = one_replace(
        text,
        "#include <optional>\n",
        "#include <csetjmp>\n#include <optional>\n",
        "Tint ICE csetjmp include",
    )
    return one_replace(
        text,
        "namespace tint {\n\n",
        "namespace tint {\n\n" + declaration,
        "Tint ICE declaration",
    )


def transform_shaderc_top(text):
    additions = """set(SPIRV-Headers_SOURCE_DIR "${BLR_GUI_DAWN_SOURCE}/third_party/spirv-headers/src")
set(SPIRV-Tools_SOURCE_DIR "${BLR_GUI_DAWN_SOURCE}/third_party/spirv-tools/src")
set(spirv-tools_SOURCE_DIR "${SPIRV-Tools_SOURCE_DIR}")
set(glslang_SOURCE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../glslang")
"""
    if additions.rstrip() in text:
        return text
    anchor = "# We depend on these for later projects, so they should come first.\n"
    return one_replace(
        text, anchor, anchor + additions, "shaderc dependency source variables"
    )


def transform_shaderc_third_party(text):
    adapter = """# Unified browser build: reuse Tint/Dawn's exact SPIRV-Tools artifacts.
# Keep this adapter in the owned shaderc clone, never in shared dependency sources.
if(NOT IS_ABSOLUTE "${BLR_GUI_DAWN_SOURCE}" OR NOT IS_ABSOLUTE "${BLR_GUI_TINT_BUILD}")
  message(FATAL_ERROR "BLR_GUI_DAWN_SOURCE and BLR_GUI_TINT_BUILD must be absolute")
endif()
set(_blr_spirv_source "${BLR_GUI_DAWN_SOURCE}/third_party/spirv-tools/src")
set(_blr_headers_source "${BLR_GUI_DAWN_SOURCE}/third_party/spirv-headers/src")
set(_blr_spirv_build "${BLR_GUI_TINT_BUILD}/third_party/spirv-tools")
add_library(SPIRV-Tools STATIC IMPORTED GLOBAL)
set_target_properties(SPIRV-Tools PROPERTIES
  IMPORTED_LOCATION "${_blr_spirv_build}/source/libSPIRV-Tools.a"
  INTERFACE_INCLUDE_DIRECTORIES "${_blr_spirv_source}/include;${_blr_spirv_source}/source;${_blr_spirv_build}")
add_library(SPIRV-Tools-opt STATIC IMPORTED GLOBAL)
set_target_properties(SPIRV-Tools-opt PROPERTIES
  IMPORTED_LOCATION "${_blr_spirv_build}/source/opt/libSPIRV-Tools-opt.a"
  INTERFACE_INCLUDE_DIRECTORIES "${_blr_spirv_source}/include;${_blr_spirv_source}/source;${_blr_spirv_build}")
"""
    source_overrides = """# Apply after Shaderc's default cache paths above.
set(SHADERC_SPIRV_TOOLS_DIR "${CMAKE_CURRENT_SOURCE_DIR}/unbuilt-spirv-tools" CACHE STRING "Disable duplicate SPIRV-Tools build" FORCE)
set(SHADERC_SPIRV_HEADERS_DIR "${CMAKE_CURRENT_SOURCE_DIR}/unbuilt-spirv-headers" CACHE STRING "Use Dawn-pinned headers via glslang" FORCE)
set(SHADERC_GLSLANG_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../glslang" CACHE STRING "Dawn-pinned glslang" FORCE)

"""
    if adapter.rstrip() in text:
        if source_overrides.rstrip() in text:
            return text
        anchor = 'set(SHADERC_ABSL_DIR "${SHADERC_THIRD_PARTY_ROOT_DIR}/abseil_cpp" CACHE STRING\n  "Location of re2 source")\n'
        return one_replace(
            text,
            anchor,
            anchor + source_overrides,
            "shaderc unified dependency path override",
        )
    anchor = "# Suppress all warnings from third-party projects.\n"
    text = one_replace(
        text, anchor, adapter + anchor, "shaderc imported Dawn SPIRV targets"
    )
    default_anchor = 'set(SHADERC_ABSL_DIR "${SHADERC_THIRD_PARTY_ROOT_DIR}/abseil_cpp" CACHE STRING\n  "Location of re2 source")\n'
    return one_replace(
        text,
        default_anchor,
        default_anchor + source_overrides,
        "shaderc unified dependency path override",
    )


def transform_files(dawn_root, shaderc_root):
    transformations = {
        dawn_root / "third_party/CMakeLists.txt": transform_dawn_cmake,
        dawn_root / "tools/fetch_dawn_dependencies.py": transform_dawn_fetch,
        dawn_root / "src/tint/utils/ice/ice.cc": transform_ice_cc,
        dawn_root / "src/tint/utils/ice/ice.h": transform_ice_h,
        shaderc_root / "CMakeLists.txt": transform_shaderc_top,
        shaderc_root / "third_party/CMakeLists.txt": transform_shaderc_third_party,
    }
    transformed = {
        path: change(path.read_text(encoding="utf-8"))
        for path, change in transformations.items()
    }
    for path, content in transformed.items():
        path.write_text(content, encoding="utf-8")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--recipe", type=Path, required=True)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    pins = json.loads((args.recipe / "pins.json").read_text(encoding="utf-8"))
    shaderc = root / "shaderc-unified/source/shaderc"
    glslang = root / "shaderc-unified/source/glslang"
    dawn = root / "tint/deps/src/dawn"
    expected = (
        (shaderc, pins["shaderc"]["revision"]),
        (glslang, pins["glslang"]["revision"]),
        (dawn, pins["dawn_tint"]["revision"]),
    )
    for path, revision in expected:
        actual = subprocess.check_output(
            ["git", "-C", str(path), "rev-parse", "HEAD"], text=True
        ).strip()
        if actual != revision:
            raise SystemExit(f"source revision mismatch at {path}: {actual}")
    transform_files(dawn, shaderc)
    print("GUI_SHADER_SOURCE_TRANSFORMS_OK pinned_bases=3 transform_groups=4")


if __name__ == "__main__":
    main()
