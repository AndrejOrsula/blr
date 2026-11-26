#!/usr/bin/env python3
"""Exercise relocatable 63-archive records and the GUI closure verifier."""

import hashlib
import json
import runpy
import subprocess
import sys
import tempfile
from copy import deepcopy
from pathlib import Path

HISTORICAL_SHADER_PINS = {
    "shaderc_v2024.4": "caa54d9779d5605aca4e1a0c0c962a3d8f4aeb31",
    "glslang_dawn_DEPS": "aa8e19e05f8b30d14b894fb2d94875bb6c8be3c6",
    "SPIRV-Headers_dawn_DEPS": "ad9184e76a66b1001c29db9b0a3e87f646c64de0",
    "SPIRV-Tools_dawn_DEPS": "ff5c50339cc1e9f34f04cb440a3e5fe89db0161d",
    "Dawn": "31e25af254ab572c77054edec4946d2244e184dd",
}
HISTORICAL_TINT_PINS = {
    "dawn_tint": "31e25af254ab572c77054edec4946d2244e184dd",
    "abseil_cpp": "dd4432fb02583b7a5b2b4fbf2012f7053e286ce0",
    "spirv_headers": "ad9184e76a66b1001c29db9b0a3e87f646c64de0",
    "spirv_tools": "ff5c50339cc1e9f34f04cb440a3e5fe89db0161d",
}


def record(root, base, relative, group, index):
    path = root / base / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    data = "wasm-archive-fixture-{}-{}".format(group, index).encode()
    path.write_bytes(data)
    return {
        "group": group,
        "path_base": base,
        "path": relative,
        "size_bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def current_source_pins(pins):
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


def must_reject(invocation, label, command=None, reason=None):
    result = subprocess.run(command or invocation, capture_output=True, text=True)
    if result.returncode == 0:
        raise SystemExit(f"archive verifier accepted invalid evidence: {label}")
    assert_rejection_reason(result, label, reason)


def assert_rejection_reason(result, label, reason):
    if reason is not None and reason not in result.stderr:
        raise SystemExit(
            f"archive verifier rejected {label} before expected check: {result.stderr}"
        )


def check_source_receipt_rejections(
    invocation,
    shader_path,
    tint_path,
    shader_receipt,
    tint_receipt,
    shader_pins,
    tint_pins,
):
    cases = (
        (
            "current shaderc with historical Tint",
            shader_pins,
            HISTORICAL_TINT_PINS,
            "unsupported pair of shaderc and Tint revisions",
        ),
        (
            "historical shaderc with current Tint",
            HISTORICAL_SHADER_PINS,
            tint_pins,
            "unsupported pair of shaderc and Tint revisions",
        ),
        (
            "unknown pin record shape",
            shader_pins,
            {**tint_pins, "unknown": {"revision": "unknown-format"}},
            "unsupported pair of shaderc and Tint revisions",
        ),
    )
    for label, shader_source_pins, tint_source_pins, reason in cases:
        shader_receipt["source_pins"] = shader_source_pins
        tint_receipt["sources"] = tint_source_pins
        shader_path.write_text(json.dumps(shader_receipt), encoding="utf-8")
        tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
        must_reject(invocation, label, reason=reason)

    shader_receipt["source_pins"] = HISTORICAL_SHADER_PINS
    tint_receipt["sources"] = {
        name: {"commit": revision, "source": "canonical receipt"}
        for name, revision in HISTORICAL_TINT_PINS.items()
    }
    tint_receipt["sources"]["optional_source"] = {"commit": "extra-pin"}
    shader_path.write_text(json.dumps(shader_receipt), encoding="utf-8")
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
    subprocess.run(invocation, check=True, capture_output=True, text=True)

    shader_receipt["source_pins"] = shader_pins
    tint_receipt["sources"] = tint_pins
    probe_baseline = deepcopy(shader_receipt["combined_link_probe"])
    for label, field, value in (
        ("nonzero semantic probe exit", "runtime_exit", 1),
        ("missing semantic assertions", "semantic_assertions", []),
    ):
        shader_receipt["combined_link_probe"] = deepcopy(probe_baseline)
        shader_receipt["combined_link_probe"][field] = value
        shader_path.write_text(json.dumps(shader_receipt), encoding="utf-8")
        tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
        must_reject(
            invocation,
            label,
            reason="shaderc receipt lacks a passing shader translation test",
        )
    shader_receipt["combined_link_probe"] = {
        "runtime_exit": 0,
        "semantic_assertions": ["WGSL output verified"],
    }
    shader_path.write_text(json.dumps(shader_receipt), encoding="utf-8")
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")


def check_archive_rejections(invocation, lists, tint_path, tint_receipt):
    missing_archive = invocation.copy()
    index = missing_archive.index("--tint-libraries") + 1
    missing_archive[index] = ";".join(lists["tint"].split(";")[:-1])
    must_reject(
        invocation,
        "missing Tint archive path",
        missing_archive,
        "invalid or duplicate archive entries in Tint receipt",
    )
    wrong_order = invocation.copy()
    paths = lists["tint"].split(";")
    paths[0], paths[1] = paths[1], paths[0]
    wrong_order[wrong_order.index("--tint-libraries") + 1] = ";".join(paths)
    must_reject(
        invocation,
        "reordered Tint archive paths",
        wrong_order,
        "invalid or duplicate archive entries in Tint receipt",
    )
    records = tint_receipt["build"]["archives"]
    original_records = records.copy()
    record = next(row for row in records if row["group"] == "tint")
    original_digest = record["sha256"]
    record["sha256"] = "0" * 64
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
    must_reject(
        invocation,
        "altered Tint archive record",
        reason="archive bytes differ from Tint receipt",
    )
    records.remove(record)
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
    must_reject(
        invocation,
        "missing Tint archive record",
        reason="invalid or duplicate archive entries in Tint receipt",
    )
    tint_receipt["build"]["archives"] = original_records
    record["sha256"] = original_digest
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")

    duplicate = invocation.copy()
    shader_archive = Path(lists["shaderc"].split(";")[0])
    relative = shader_archive.resolve().relative_to(
        Path(invocation[invocation.index("--dependencies-root") + 1]).resolve()
    )
    tint_records = tint_receipt["build"]["archives"]
    tint_record = next(row for row in tint_records if row["group"] == "tint")
    original_path_base = tint_record.get("path_base", ".")
    original_path = tint_record["path"]
    original_size = tint_record.get("size_bytes", tint_record.get("size"))
    original_digest = tint_record["sha256"]
    tint_record["path_base"] = "."
    tint_record["path"] = relative.as_posix()
    tint_record["size_bytes"] = shader_archive.stat().st_size
    tint_record["sha256"] = hashlib.sha256(shader_archive.read_bytes()).hexdigest()
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
    tint_paths = lists["tint"].split(";")
    tint_paths[0] = str(shader_archive)
    duplicate[duplicate.index("--tint-libraries") + 1] = ";".join(tint_paths)
    must_reject(
        invocation,
        "cross-group duplicate archive path",
        duplicate,
        "GUI linker requires exactly 63 distinct archives",
    )
    tint_record["path_base"] = original_path_base
    tint_record["path"] = original_path
    tint_record["size_bytes"] = original_size
    tint_record["sha256"] = original_digest
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")


def check_flag_rejections(invocation, path_map, tint_path, tint_receipt):
    invalid = (
        ("build_script_sha256", "0" * 64),
        (
            "effective_cmake_flags",
            {
                "CMAKE_C_FLAGS": f"-O2 -msimd128 {path_map}",
                "CMAKE_CXX_FLAGS": f"-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti {path_map}",
            },
        ),
        (
            "effective_cmake_flags",
            {
                "CMAKE_C_FLAGS": "-O2 -pthread -msimd128",
                "CMAKE_CXX_FLAGS": f"-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti {path_map}",
            },
        ),
        (
            "effective_cmake_flags",
            {
                "CMAKE_C_FLAGS": f"-O2 -pthread -msimd128 {path_map}",
                "CMAKE_CXX_FLAGS": "-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti",
            },
        ),
        (
            "effective_cmake_flags",
            {
                "CMAKE_C_FLAGS": f"-O2 -msimd128 {path_map}",
                "CMAKE_CXX_FLAGS": f"-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti {path_map}",
            },
        ),
        (
            "effective_cmake_flags",
            {
                "CMAKE_C_FLAGS": f"-O2 -msimd128 {path_map}",
                "CMAKE_CXX_FLAGS": f"-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti {path_map}",
            },
        ),
        (
            "effective_cmake_flags",
            {
                "CMAKE_C_FLAGS": f"-O2 -pthread -msimd128 {path_map}",
                "CMAKE_CXX_FLAGS": "-O2 -pthread -msimd128 -fexceptions -fno-rtti",
            },
        ),
        (
            "effective_cmake_flags",
            {
                "CMAKE_C_FLAGS": f"-O2 -pthread -msimd128 {path_map}",
                "CMAKE_CXX_FLAGS": f"-O2 -pthread -msimd128 -fno-exceptions -fexceptions -fno-rtti {path_map}",
            },
        ),
    )
    for field, value in invalid:
        original = tint_receipt["build"].get(field)
        tint_receipt["build"][field] = value
        tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
        result = subprocess.run(invocation, capture_output=True, text=True)
        if result.returncode == 0 or "Tint receipt" not in result.stderr:
            raise SystemExit(
                f"archive verifier failed to validate Tint evidence: {field}"
            )
        tint_receipt["build"][field] = original
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")

    effective = tint_receipt["build"]["effective_cmake_flags"]
    for malformed in (None, []):
        original = tint_receipt["build"]["effective_cmake_flags"]
        tint_receipt["build"]["effective_cmake_flags"] = malformed
        tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
        must_reject(
            invocation,
            "non-object effective CMake flags",
            reason="Tint receipt lacks effective generated CMake C/C++ flags",
        )
        tint_receipt["build"]["effective_cmake_flags"] = original
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")

    original_cxx_flags = effective["CMAKE_CXX_FLAGS"]
    effective["CMAKE_CXX_FLAGS"] = (
        f"-O2 -pthread -msimd128 -fexceptions -fno-exceptions {path_map}"
    )
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
    must_reject(
        invocation,
        "missing C++ RTTI ABI flag",
        reason="Tint receipt effective C++ flags changed no-exceptions/no-RTTI ABI",
    )
    effective["CMAKE_CXX_FLAGS"] = original_cxx_flags
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")

    effective["CMAKE_CXX_FLAGS"] = (
        f"-O2 -pthread -msimd128 -fexceptions -fexceptions "
        f"-fno-exceptions -fno-rtti {path_map}"
    )
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
    result = subprocess.run(invocation, capture_output=True, text=True)
    if result.returncode or "GUI_ARCHIVE_INPUTS_OK count=63" not in result.stdout:
        raise SystemExit(
            f"archive verifier rejected valid final exception mode: {result.stderr}"
        )
    effective["CMAKE_CXX_FLAGS"] = original_cxx_flags
    tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")


def verify_pin_normalization(verifier):
    normalize = runpy.run_path(str(verifier))["normalize_pins"]
    if any(normalize(value) is not None for value in (None, [], [1])):
        raise SystemExit("archive verifier accepted a non-object source-pin record")
    canonical = {"source": {"commit": "revision", "metadata": "kept"}}
    if normalize(canonical) != {"source": "revision"}:
        raise SystemExit(
            "archive verifier rejected a canonical commit-object source pin"
        )
    if normalize({"source": {"revision": "unknown-shape"}}) is not None:
        raise SystemExit("archive verifier accepted an unknown source-pin record shape")


def export_archive_lists(recipe, root, pins):
    lists = {}
    for group in ("shaderc", "tint", "abseil", "spirv"):
        result = subprocess.run(
            [
                sys.executable,
                str(recipe / "export-archive-list.py"),
                "--dependencies-root",
                str(root),
                "--group",
                group,
            ],
            text=True,
            capture_output=True,
            check=True,
        )
        values = result.stdout.strip().split(";")
        expected_count = {"shaderc": 4, "tint": 48, "abseil": 9, "spirv": 2}[group]
        if len(values) != expected_count:
            raise SystemExit(f"wrong exported {group} list length")
        relative_paths = {
            "shaderc": [
                f"shaderc-unified/sysroot/lib/libshader-fixture-{i}.a" for i in range(4)
            ],
            "tint": [
                f"tint/deps/build/tint/src/tint/libtint-fixture-{i:02}.a"
                for i in range(48)
            ],
            "abseil": [
                f"tint/deps/build/tint/third_party/abseil/absl/{relative}"
                for relative in pins["archives"]["abseil_paths"]
            ],
            "spirv": [
                f"tint/deps/build/tint/third_party/spirv-tools/libSPIRV-fixture-{i}.a"
                for i in range(2)
            ],
        }[group]
        expected_paths = [str(root / relative) for relative in relative_paths]
        if values != expected_paths:
            raise SystemExit(f"exported {group} archives are not in receipt order")
        lists[group] = result.stdout.strip()
    return lists


def verify_tampered_export_rejected(recipe, root, changed):
    changed.write_bytes(b"tampered")
    result = subprocess.run(
        [
            sys.executable,
            str(recipe / "export-archive-list.py"),
            "--dependencies-root",
            str(root),
            "--group",
            "tint",
        ],
        capture_output=True,
    )
    if result.returncode == 0:
        raise SystemExit("archive export accepted tampered bytes")
    changed.write_bytes(b"wasm-archive-fixture-tint-0")


def main():
    recipe = Path(__file__).resolve().parent
    verifier = recipe.parent / "verify-archive-inputs.py"
    verify_pin_normalization(verifier)
    pins = json.loads((recipe / "pins.json").read_text(encoding="utf-8"))
    shader_pins, tint_pins = current_source_pins(pins)
    with tempfile.TemporaryDirectory(prefix="blr-shader-archive-fixture-") as temporary:
        root = Path(temporary) / "dependencies root with spaces"
        root.mkdir()
        shader_records = [
            record(
                root,
                "shaderc-unified",
                f"sysroot/lib/libshader-fixture-{i}.a",
                "shaderc",
                i,
            )
            for i in range(4)
        ]
        tint_records = [
            record(
                root,
                "tint",
                f"deps/build/tint/src/tint/libtint-fixture-{i:02}.a",
                "tint",
                i,
            )
            for i in range(48)
        ]
        absl_records = [
            record(
                root,
                "tint",
                f"deps/build/tint/third_party/abseil/absl/{relative}",
                "abseil",
                i,
            )
            for i, relative in enumerate(pins["archives"]["abseil_paths"])
        ]
        spirv_records = [
            record(
                root,
                "tint",
                f"deps/build/tint/third_party/spirv-tools/libSPIRV-fixture-{i}.a",
                "spirv",
                i,
            )
            for i in range(2)
        ]
        shader_receipt = {
            "source_pins": shader_pins,
            "archive_closure": {"count": 63},
            "sysroot": {"installed_archives": shader_records},
            "combined_link_probe": {
                "runtime_exit": 0,
                "semantic_assertions": ["WGSL output verified"],
            },
        }
        escaped_root = str(root).replace("\\", "\\\\").replace('"', '\\"')
        path_map = f'-ffile-prefix-map="{escaped_root}"=/blr-shader-dependencies'
        tint_receipt = {
            "sources": tint_pins,
            "build": {
                "archives": tint_records + absl_records + spirv_records,
                "effective_cmake_flags": {
                    "CMAKE_C_FLAGS": f"-O2 -pthread -msimd128 {path_map}",
                    "CMAKE_CXX_FLAGS": f"-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti {path_map}",
                },
                "build_script_sha256": hashlib.sha256(
                    (recipe / "build.sh").read_bytes()
                ).hexdigest(),
            },
        }
        (root / "shaderc-unified").mkdir(parents=True, exist_ok=True)
        (root / "tint").mkdir(parents=True, exist_ok=True)
        shader_path = root / "shaderc-unified/receipt.json"
        tint_path = root / "tint/receipt.json"
        shader_path.write_text(json.dumps(shader_receipt), encoding="utf-8")
        tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
        lists = export_archive_lists(recipe, root, pins)
        changed = root / "tint" / "deps/build/tint/src/tint/libtint-fixture-00.a"
        verify_tampered_export_rejected(recipe, root, changed)
        invocation = [
            sys.executable,
            str(verifier),
            "--shaderc-receipt",
            str(shader_path),
            "--tint-receipt",
            str(tint_path),
            "--dependencies-root",
            str(root),
            "--shaderc-libraries",
            lists["shaderc"],
            "--tint-libraries",
            lists["tint"],
            "--abseil-libraries",
            lists["abseil"],
            "--spirv-libraries",
            lists["spirv"],
        ]
        subprocess.run(invocation, check=True, capture_output=True, text=True)
        check_source_receipt_rejections(
            invocation,
            shader_path,
            tint_path,
            shader_receipt,
            tint_receipt,
            shader_pins,
            tint_pins,
        )
        check_archive_rejections(invocation, lists, tint_path, tint_receipt)
        check_flag_rejections(invocation, path_map, tint_path, tint_receipt)
    print(
        "GUI_SHADER_ARCHIVE_EXPORT_FIXTURE_OK synthetic_records=63 order=preserved tamper=rejected"
    )


if __name__ == "__main__":
    main()
