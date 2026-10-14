#!/usr/bin/env python3
"""Exercise relocatable 63-archive records and the GUI closure verifier."""

import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

SHADER_PINS = {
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


def main():
    recipe = Path(__file__).resolve().parent
    verifier = recipe.parent / "verify-archive-inputs.py"
    pins = json.loads((recipe / "pins.json").read_text(encoding="utf-8"))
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
            "source_pins": SHADER_PINS,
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
            "sources": TINT_PINS,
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
                    f"shaderc-unified/sysroot/lib/libshader-fixture-{i}.a"
                    for i in range(4)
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
        changed = root / "tint" / "deps/build/tint/src/tint/libtint-fixture-00.a"
        changed.write_bytes(b"tampered")
        rejected = subprocess.run(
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
        if rejected.returncode == 0:
            raise SystemExit("archive export accepted tampered bytes")
        record_data = "wasm-archive-fixture-tint-0".encode()
        changed.write_bytes(record_data)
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
        for field, value in (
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
        ):
            original = tint_receipt["build"].get(field)
            tint_receipt["build"][field] = value
            tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
            rejected = subprocess.run(invocation, capture_output=True, text=True)
            if rejected.returncode == 0:
                raise SystemExit(
                    f"archive verifier accepted invalid Tint producer evidence: {field}"
                )
            tint_receipt["build"][field] = original
        tint_path.write_text(json.dumps(tint_receipt), encoding="utf-8")
    print(
        "GUI_SHADER_ARCHIVE_EXPORT_FIXTURE_OK synthetic_records=63 order=preserved tamper=rejected"
    )


if __name__ == "__main__":
    main()
