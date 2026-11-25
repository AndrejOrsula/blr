#!/usr/bin/env python3
"""Check the final WebGPU link closure against exact shaderc and Tint receipts."""

import argparse
import hashlib
import json
import shlex
from pathlib import Path

HISTORICAL_SOURCE_PINS = (
    (
        {
            "shaderc_v2024.4": "caa54d9779d5605aca4e1a0c0c962a3d8f4aeb31",
            "glslang_dawn_DEPS": "aa8e19e05f8b30d14b894fb2d94875bb6c8be3c6",
            "SPIRV-Headers_dawn_DEPS": "ad9184e76a66b1001c29db9b0a3e87f646c64de0",
            "SPIRV-Tools_dawn_DEPS": "ff5c50339cc1e9f34f04cb440a3e5fe89db0161d",
            "Dawn": "31e25af254ab572c77054edec4946d2244e184dd",
        },
        {
            "dawn_tint": "31e25af254ab572c77054edec4946d2244e184dd",
            "abseil_cpp": "dd4432fb02583b7a5b2b4fbf2012f7053e286ce0",
            "spirv_headers": "ad9184e76a66b1001c29db9b0a3e87f646c64de0",
            "spirv_tools": "ff5c50339cc1e9f34f04cb440a3e5fe89db0161d",
        },
    ),
)


def normalize_pins(value):
    if not isinstance(value, dict) or not all(isinstance(name, str) for name in value):
        return None
    normalized = {}
    for name, pin in value.items():
        if isinstance(pin, dict):
            pin = pin.get("commit")
        if not isinstance(pin, str):
            return None
        normalized[name] = pin
    return normalized


def current_source_pins():
    pins = json.loads(
        (Path(__file__).resolve().parent / "dependencies/pins.json").read_text(
            encoding="utf-8"
        )
    )
    dawn = pins["dawn_tint"]["revision"]
    return (
        {
            f"shaderc_{pins['shaderc']['version']}": pins["shaderc"]["revision"],
            "glslang_dawn_DEPS": pins["glslang"]["revision"],
            "SPIRV-Headers_dawn_DEPS": pins["spirv_headers"]["revision"],
            "SPIRV-Tools_dawn_DEPS": pins["spirv_tools"]["revision"],
            "Dawn": dawn,
        },
        {
            "dawn_tint": dawn,
            "abseil_cpp": pins["abseil_cpp"]["revision"],
            "spirv_headers": pins["spirv_headers"]["revision"],
            "spirv_tools": pins["spirv_tools"]["revision"],
        },
    )


def coherent_source_pins(shaderc, tint):
    shader_pins = normalize_pins(shaderc.get("source_pins"))
    tint_pins = normalize_pins(tint.get("sources"))
    if shader_pins is None or tint_pins is None:
        return None
    for expected_shader, expected_tint in (
        current_source_pins(),
        *HISTORICAL_SOURCE_PINS,
    ):
        if all(
            shader_pins.get(name) == revision
            for name, revision in expected_shader.items()
        ) and all(
            tint_pins.get(name) == revision for name, revision in expected_tint.items()
        ):
            return expected_tint
    return None


def verify_source_receipts(shaderc, tint):
    tint_source_pins = coherent_source_pins(shaderc, tint)
    if tint_source_pins is None:
        fail(
            "shaderc and Tint receipts do not match a supported coherent source pin set"
        )
    if shaderc.get("archive_closure", {}).get("count") != 63:
        fail("unified shaderc receipt does not attest a 63-archive closure")
    probe = shaderc.get("combined_link_probe", {})
    if probe.get("runtime_exit") != 0 or not probe.get("semantic_assertions"):
        fail("unified shaderc-to-Tint semantic smoke did not pass")
    return tint_source_pins


def verify_tint_flags(tint, root):
    tint_build = tint.get("build", {})
    effective = tint_build.get("effective_cmake_flags")
    required = ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS")
    if not isinstance(effective, dict) or not all(
        isinstance(effective.get(key), str) for key in required
    ):
        fail("Tint receipt lacks effective generated CMake C/C++ flags")
    build_script = Path(__file__).resolve().parent / "dependencies/build.sh"
    if tint_build.get("build_script_sha256") != sha(build_script):
        fail("Tint receipt was not produced by the current maintained build.sh")
    expected_map = f"-ffile-prefix-map={root}=/blr-shader-dependencies"
    parsed = {key: shlex.split(effective[key]) for key in required}
    verify_common_wasm_flags(parsed["CMAKE_C_FLAGS"], expected_map, "C")
    verify_common_wasm_flags(parsed["CMAKE_CXX_FLAGS"], expected_map, "C++")
    verify_cxx_abi_flags(parsed["CMAKE_CXX_FLAGS"])


def verify_common_wasm_flags(flags, expected_map, language):
    if expected_map not in flags:
        fail(
            f"Tint receipt effective {language} flags lack the dependency-root path map"
        )
    if "-pthread" not in flags or "-msimd128" not in flags:
        fail(f"Tint receipt effective {language} flags changed the pinned Wasm ABI")


def verify_cxx_abi_flags(flags):
    if "-fno-exceptions" not in flags or "-fno-rtti" not in flags:
        fail("Tint receipt effective C++ flags changed no-exceptions/no-RTTI ABI")
    exception_flags = [
        flag for flag in flags if flag in ("-fexceptions", "-fno-exceptions")
    ]
    if not exception_flags or exception_flags[-1] != "-fno-exceptions":
        fail("Tint receipt effective C++ flags changed the final exception mode")


def verify_archive_closure(args, root, shaderc, tint):
    shaderc_paths = records_for(args.shaderc_libraries)
    tint_paths = records_for(args.tint_libraries)
    abseil_paths = records_for(args.abseil_libraries)
    spirv_paths = records_for(args.spirv_libraries)
    shader_records = shaderc.get("sysroot", {}).get("installed_archives", [])
    tint_records = tint.get("build", {}).get("archives", [])
    check_records(shaderc_paths, shader_records, "shaderc", root, "shaderc")
    check_records(tint_paths, tint_records, "Tint", root, "tint")
    check_records(abseil_paths, tint_records, "Abseil", root, "abseil")
    check_records(spirv_paths, tint_records, "SPIRV-Tools", root, "spirv")
    ordered = shaderc_paths + tint_paths + abseil_paths + spirv_paths
    if len(ordered) != 63 or len(set(ordered)) != 63:
        fail("GUI link closure must have exactly 63 unique ordered archives")
    if any("shaderc_combined" in path.name for path in ordered):
        fail("combined shaderc archive is forbidden")
    print("GUI_ARCHIVE_INPUTS_OK count=63 unified_shaderc_tint_smoke=passed")


def fail(message):
    raise SystemExit(message)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def records_for(text):
    return [Path(value) for value in text.split(";")]


def check_records(paths, records, label, root, group):
    def record_path(row):
        base = Path(row.get("path_base", "."))
        if base.is_absolute() or ".." in base.parts:
            fail(f"unsafe path_base in {label} receipt")
        relative = Path(row["path"])
        if relative.is_absolute() or ".." in relative.parts:
            fail(f"unsafe archive path in {label} receipt")
        candidate = root / base / relative
        if candidate.is_symlink():
            fail(f"archive path is a symlink in {label} receipt")
        resolved = candidate.resolve(strict=True)
        try:
            resolved.relative_to(root)
        except ValueError:
            fail(f"archive escapes dependencies root in {label} receipt")
        return resolved

    selected = [row for row in records if row.get("group", group) == group]
    record_paths = [record_path(row) for row in selected]
    expected = {
        path: (row.get("size_bytes", row.get("size")), row["sha256"])
        for path, row in zip(record_paths, selected)
    }
    if len(expected) != len(selected) or paths != record_paths:
        fail(f"invalid or duplicate archive entries in {label} receipt")
    for path in paths:
        record = expected.get(path)
        if record is None:
            fail(f"archive is absent from {label} receipt: {path}")
        size, digest = record
        if path.is_symlink() or not path.is_file() or path.stat().st_size != size:
            fail(f"archive path or size differs from {label} receipt: {path}")
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            fail(f"archive bytes differ from {label} receipt: {path}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--shaderc-receipt", type=Path, required=True)
    parser.add_argument("--tint-receipt", type=Path, required=True)
    parser.add_argument("--dependencies-root", type=Path, required=True)
    parser.add_argument("--shaderc-libraries", required=True)
    parser.add_argument("--tint-libraries", required=True)
    parser.add_argument("--abseil-libraries", required=True)
    parser.add_argument("--spirv-libraries", required=True)
    args = parser.parse_args()
    root = args.dependencies_root.resolve(strict=True)
    if not root.is_dir():
        fail("dependencies root is not a directory")
    shaderc = json.loads(args.shaderc_receipt.read_text(encoding="utf-8"))
    tint = json.loads(args.tint_receipt.read_text(encoding="utf-8"))
    verify_source_receipts(shaderc, tint)
    verify_tint_flags(tint, root)
    verify_archive_closure(args, root, shaderc, tint)


if __name__ == "__main__":
    main()
