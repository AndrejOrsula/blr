#!/usr/bin/env python3
"""Check the final WebGPU link closure against exact shaderc and Tint receipts."""

import argparse
import hashlib
import json
import shlex
from pathlib import Path

SHADERC_PINS = {
    "shaderc_v2024.4": "caa54d9779d5605aca4e1a0c0c962a3d8f4aeb31",
    "glslang_dawn_DEPS": "aa8e19e05f8b30d14b894fb2d94875bb6c8be3c6",
    "SPIRV-Headers_dawn_DEPS": "ad9184e76a66b1001c29db9b0a3e87f646c64de0",
    "SPIRV-Tools_dawn_DEPS": "ff5c50339cc1e9f34f04cb440a3e5fe89db0161d",
    "Dawn": "31e25af254ab572c77054edec4946d2244e184dd",
}
TINT_PINS = {
    "dawn_tint": "31e25af254ab572c77054edec4946d2244e184dd",
    "abseil_cpp": "dd4432fb02583b7a5b2b4fbf2012f7053e286ce0",
    "spirv_headers": "ad9184e76a66b1001c29db9b0a3e87f646c64de0",
    "spirv_tools": "ff5c50339cc1e9f34f04cb440a3e5fe89db0161d",
}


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
    if shaderc.get("source_pins") != SHADERC_PINS:
        fail("unified shaderc receipt source pins differ from the maintained GUI pins")
    if shaderc.get("archive_closure", {}).get("count") != 63:
        fail("unified shaderc receipt does not attest a 63-archive closure")
    probe = shaderc.get("combined_link_probe", {})
    if probe.get("runtime_exit") != 0 or not probe.get("semantic_assertions"):
        fail("unified shaderc-to-Tint semantic smoke did not pass")
    for name, revision in TINT_PINS.items():
        recorded = tint.get("sources", {}).get(name)
        if isinstance(recorded, dict):
            recorded = recorded.get("commit")
        if recorded != revision:
            fail(f"Tint receipt source pin mismatch: {name}")
    tint_build = tint.get("build", {})
    effective = tint_build.get("effective_cmake_flags")
    if not isinstance(effective, dict) or not all(
        isinstance(effective.get(key), str)
        for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS")
    ):
        fail("Tint receipt lacks effective generated CMake C/C++ flags")
    build_script = Path(__file__).resolve().parent / "dependencies/build.sh"
    if tint_build.get("build_script_sha256") != sha(build_script):
        fail("Tint receipt was not produced by the current maintained build.sh")
    expected_map = f"-ffile-prefix-map={root}=/blr-shader-dependencies"
    parsed_flags = {
        key: shlex.split(effective[key]) for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS")
    }
    for key, flags in parsed_flags.items():
        if expected_map not in flags:
            fail(f"Tint receipt effective {key} lacks the dependency-root path map")
        if "-pthread" not in flags or "-msimd128" not in flags:
            fail(f"Tint receipt effective {key} changed the pinned Wasm ABI")
    cxx_flags = parsed_flags["CMAKE_CXX_FLAGS"]
    if "-fno-exceptions" not in cxx_flags or "-fno-rtti" not in cxx_flags:
        fail("Tint receipt effective C++ flags changed no-exceptions/no-RTTI ABI")
    exception_flags = [
        flag for flag in cxx_flags if flag in ("-fexceptions", "-fno-exceptions")
    ]
    if not exception_flags or exception_flags[-1] != "-fno-exceptions":
        fail("Tint receipt effective C++ flags changed the final exception mode")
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


if __name__ == "__main__":
    main()
