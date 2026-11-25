#!/usr/bin/env python3
"""Hash and export the ordered unified shader archive closure after its semantic probe."""

import argparse
import hashlib
import json
import shlex
import subprocess
from pathlib import Path


def fail(message):
    raise SystemExit(message)


def sha(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def list_archives(directory, pattern):
    return sorted(
        path
        for path in directory.glob(pattern)
        if path.is_file() and not path.is_symlink()
    )


def archive_records(paths, root, group, path_base):
    base = root / path_base
    return [
        {
            "group": group,
            "path_base": path_base,
            "path": path.relative_to(base).as_posix(),
            "size_bytes": path.stat().st_size,
            "sha256": sha(path),
        }
        for path in paths
    ]


def git_revision(path):
    return subprocess.check_output(
        ["git", "-C", str(path), "rev-parse", "HEAD"], text=True
    ).strip()


def git_diff_hash(path):
    raw = subprocess.check_output(["git", "-C", str(path), "diff", "--binary"])
    return hashlib.sha256(raw).hexdigest()


def effective_tint_cmake_flags(cmake_cache, dependencies_root):
    cache_values = read_tint_cmake_cache(cmake_cache)
    parsed_flags = {
        key: shlex.split(cache_values[key])
        for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS")
    }
    verify_common_tint_flags(parsed_flags, dependencies_root)
    verify_tint_cxx_abi(parsed_flags["CMAKE_CXX_FLAGS"])
    return {key: cache_values[key] for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS")}


def read_tint_cmake_cache(cmake_cache):
    if not cmake_cache.is_file():
        fail(f"Tint CMake cache is missing: {cmake_cache}")
    cache_values = {}
    for line in cmake_cache.read_text(encoding="utf-8").splitlines():
        key, separator, value = line.partition("=")
        if separator and key.split(":", 1)[0] in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS"):
            cache_values[key.split(":", 1)[0]] = value
    required = ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS")
    if not all(key in cache_values for key in required):
        fail("Tint CMake cache lacks effective C and C++ compiler flags")
    return cache_values


def verify_common_tint_flags(parsed_flags, dependencies_root):
    expected_path_map = (
        f"-ffile-prefix-map={dependencies_root}=/blr-shader-dependencies"
    )
    for key, flags in parsed_flags.items():
        if expected_path_map not in flags:
            fail(f"effective Tint {key} lost the shader dependency-root path map")
        if "-pthread" not in flags or "-msimd128" not in flags:
            fail(f"effective Tint {key} changed the pinned Wasm ABI flags")


def verify_tint_cxx_abi(cxx_flags):
    verify_tint_cxx_capabilities(cxx_flags)
    verify_final_exception_mode(cxx_flags)


def verify_tint_cxx_capabilities(cxx_flags):
    if "-fno-exceptions" not in cxx_flags or "-fno-rtti" not in cxx_flags:
        fail("effective Tint C++ flags changed the pinned no-exceptions/no-RTTI ABI")


def verify_final_exception_mode(cxx_flags):
    exception_flags = [
        flag for flag in cxx_flags if flag in ("-fexceptions", "-fno-exceptions")
    ]
    if not exception_flags or exception_flags[-1] != "-fno-exceptions":
        fail("effective Tint C++ flags changed the final exception mode")


def verify_source_identity(root, recipe, acquired):
    if acquired.get("schema") != "blr-gui-shader-acquisition-v1":
        fail("missing exact shader-source acquisition receipt")
    patcher = recipe / "patch_sources.py"
    patch_hashes = {patcher.name: sha(patcher)}
    if acquired.get("patch_sha256") != patch_hashes:
        fail("maintained patch bytes differ from the acquisition receipt")
    shader_source = root / "shaderc-unified/source/shaderc"
    glslang_source = root / "shaderc-unified/source/glslang"
    dawn_source = root / "tint/deps/src/dawn"
    sources = {
        "shaderc": git_revision(shader_source),
        "glslang": git_revision(glslang_source),
        "dawn_tint": git_revision(dawn_source),
        "abseil_cpp": git_revision(dawn_source / "third_party/abseil-cpp"),
        "spirv_headers": git_revision(dawn_source / "third_party/spirv-headers/src"),
        "spirv_tools": git_revision(dawn_source / "third_party/spirv-tools/src"),
    }
    if sources != acquired.get("source_pins"):
        fail("source tree revisions changed since acquisition")
    diffs = {
        "shaderc": git_diff_hash(shader_source),
        "dawn_tint": git_diff_hash(dawn_source),
    }
    if diffs != acquired.get("source_diff_sha256"):
        fail("patched source tree changed since acquisition")
    return sources, diffs, patch_hashes


def collect_archive_paths(root, recipe, pins):
    shaderc_archives = [
        root / "shaderc-unified/sysroot/lib/libshaderc.a",
        root / "shaderc-unified/sysroot/lib/libshaderc_util.a",
        root / "shaderc-unified/sysroot/lib/libSPIRV.a",
        root / "shaderc-unified/sysroot/lib/libglslang.a",
    ]
    tint_build = root / "tint/deps/build/tint"
    effective_flags = effective_tint_cmake_flags(tint_build / "CMakeCache.txt", root)
    build_script_sha256 = sha(recipe / "build.sh")
    tint_archives = list_archives(tint_build / "src/tint", "libtint*.a")
    abseil_archives = [
        tint_build / "third_party/abseil/absl" / relative
        for relative in pins["archives"]["abseil_paths"]
    ]
    spirv_archives = [
        tint_build / "third_party/spirv-tools/source/libSPIRV-Tools.a",
        tint_build / "third_party/spirv-tools/source/opt/libSPIRV-Tools-opt.a",
    ]
    return (
        shaderc_archives,
        tint_archives,
        abseil_archives,
        spirv_archives,
        effective_flags,
        build_script_sha256,
    )


def validate_archive_closure(groups):
    validate_archive_counts(groups)
    all_archives = [path for group in groups for path in group]
    validate_archive_members(all_archives)
    return all_archives


def validate_archive_counts(groups):
    counts = tuple(map(len, groups))
    if counts != (4, 48, 9, 2) or sum(counts) != 63:
        fail(f"unexpected unified static archive counts: {counts}")


def validate_archive_members(all_archives):
    if len(set(all_archives)) != 63 or any(
        "combined" in path.name.lower() for path in all_archives
    ):
        fail("archive closure contains duplicates or a combined shaderc archive")
    for path in all_archives:
        if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
            fail(f"missing, empty, or symlinked archive: {path}")
    return all_archives


def write_archive_manifests(root, all_archives):
    root_relative = [path.relative_to(root).as_posix() for path in all_archives]
    (root / "archive-paths.txt").write_text(
        "".join(f"{relative}\n" for relative in root_relative), encoding="utf-8"
    )
    (root / "archive-sha256.txt").write_text(
        "".join(
            f"{sha(path)}  {relative}\n"
            for path, relative in zip(all_archives, root_relative)
        ),
        encoding="utf-8",
    )


def verify_semantic_probe(root, recipe):
    probe_js = root / "shaderc-unified/shaderc_to_tint.js"
    probe_wasm = root / "shaderc-unified/shaderc_to_tint.wasm"
    probe_source = root / "probes/shaderc_to_tint.cc"
    expected_probe = recipe / "shaderc_to_tint.cc"
    probe_stdout = root / "logs/shaderc-to-tint-node.stdout"
    probe_exit = root / "logs/shaderc-to-tint-node.exit"
    verify_probe_outputs(probe_js, probe_wasm)
    verify_probe_source(probe_source, expected_probe)
    verify_probe_result(probe_exit, probe_stdout)
    return probe_js, probe_wasm


def verify_probe_outputs(probe_js, probe_wasm):
    if (
        not probe_js.is_file()
        or not probe_wasm.is_file()
        or probe_wasm.stat().st_size < 1_000_000
    ):
        fail("semantic probe outputs are missing")


def verify_probe_source(probe_source, expected_probe):
    if not probe_source.is_file() or sha(probe_source) != sha(expected_probe):
        fail("semantic probe source differs from maintained fixture")


def verify_probe_result(probe_exit, probe_stdout):
    if (
        not probe_exit.is_file()
        or probe_exit.read_text(encoding="utf-8").strip() != "0"
    ):
        fail("Node semantic probe did not record direct exit 0")
    output = probe_stdout.read_text(encoding="utf-8") if probe_stdout.is_file() else ""
    if "@compute @workgroup_size(1u, 1u, 1u)" not in output:
        fail("Node probe stdout does not contain expected WGSL semantics")


def build_receipt_payloads(
    pins,
    jobs,
    sources,
    diffs,
    patch_hashes,
    effective_cmake_flags,
    build_script_sha256,
    shader_records,
    tint_records,
    probe_js,
    probe_wasm,
):
    shader_pins = {
        f"shaderc_{pins['shaderc']['version']}": sources["shaderc"],
        "glslang_dawn_DEPS": sources["glslang"],
        "SPIRV-Headers_dawn_DEPS": sources["spirv_headers"],
        "SPIRV-Tools_dawn_DEPS": sources["spirv_tools"],
        "Dawn": sources["dawn_tint"],
    }
    tint_pins = {
        "dawn_tint": sources["dawn_tint"],
        "abseil_cpp": sources["abseil_cpp"],
        "spirv_headers": sources["spirv_headers"],
        "spirv_tools": sources["spirv_tools"],
    }
    shader_receipt = {
        "schema": "blr-gui-unified-shaderc-v1",
        "qualification": "this invocation built the exact source pins and passed the Node semantic probe; Blender GUI qualification remains open",
        "source_pins": shader_pins,
        "toolchain": {"emcc": pins["toolchain"]["emcc_version"], "jobs": jobs},
        "archive_closure": {
            "count": 63,
            "groups": {"shaderc": 4, "tint": 48, "abseil": 9, "spirv": 2},
            "link_group_count": 1,
            "combined_shaderc_archive": False,
            "ordered_archive_manifest": "../archive-paths.txt",
        },
        "sysroot": {"installed_archives": shader_records},
        "combined_link_probe": {
            "source": "../probes/shaderc_to_tint.cc",
            "js": "shaderc_to_tint.js",
            "wasm": "shaderc_to_tint.wasm",
            "runtime_exit": 0,
            "semantic_assertions": [
                "shaderc compiled GLSL compute source into SPIR-V",
                "Tint SPIR-V reader accepted those words in the same Wasm process",
                "WGSL contained @compute and @workgroup_size(1u, 1u, 1u)",
            ],
            "link_flags": pins["wasm_probe"],
            "node_version": pins["toolchain"]["node_version"],
            "wasm_sha256": sha(probe_wasm),
            "js_sha256": sha(probe_js),
        },
        "source_diff_sha256": diffs,
        "patch_sha256": patch_hashes,
    }
    tint_receipt = {
        "schema": "blr-gui-tint-dependencies-v1",
        "qualification": "this invocation built the exact source pins; Blender GUI qualification remains open",
        "sources": tint_pins,
        "toolchain": {"emcc": pins["toolchain"]["emcc_version"], "jobs": jobs},
        "build": {
            "archives": tint_records,
            "archive_counts": {"tint": 48, "abseil": 9, "spirv": 2},
            "cmake_generator": pins["toolchain"]["generator"],
            "flags": ["-O2", "-pthread", "-msimd128", "-fno-exceptions", "-fno-rtti"],
            "effective_cmake_flags": effective_cmake_flags,
            "build_script_sha256": build_script_sha256,
            "main_stack_bytes": pins["wasm_probe"]["main_stack_bytes"],
            "pthread_stack_bytes": pins["wasm_probe"]["pthread_stack_bytes"],
        },
        "source_diff_sha256": diffs,
        "patch_sha256": patch_hashes,
    }
    return shader_receipt, tint_receipt


def write_receipts(root, shader_receipt, tint_receipt):
    for path, payload in (
        (root / "shaderc-unified/receipt.json", shader_receipt),
        (root / "tint/receipt.json", tint_receipt),
    ):
        path.write_text(
            json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        path.chmod(0o600)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--recipe", type=Path, required=True)
    parser.add_argument("--jobs", type=int, required=True)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    recipe = args.recipe.resolve(strict=True)
    if not 1 <= args.jobs <= 4:
        fail("jobs must be from 1 through 4")
    pins = json.loads((recipe / "pins.json").read_text(encoding="utf-8"))
    acquired = json.loads((root / "acquisition.json").read_text(encoding="utf-8"))
    sources, diffs, patch_hashes = verify_source_identity(root, recipe, acquired)
    (
        shaderc_archives,
        tint_archives,
        abseil_archives,
        spirv_archives,
        effective_cmake_flags,
        build_script_sha256,
    ) = collect_archive_paths(root, recipe, pins)
    groups = (shaderc_archives, tint_archives, abseil_archives, spirv_archives)
    all_archives = validate_archive_closure(groups)
    write_archive_manifests(root, all_archives)
    shader_records = archive_records(
        shaderc_archives, root, "shaderc", "shaderc-unified"
    )
    tint_records = (
        archive_records(tint_archives, root, "tint", "tint")
        + archive_records(abseil_archives, root, "abseil", "tint")
        + archive_records(spirv_archives, root, "spirv", "tint")
    )
    probe_js, probe_wasm = verify_semantic_probe(root, recipe)
    shader_records = archive_records(
        shaderc_archives, root, "shaderc", "shaderc-unified"
    )
    tint_records = (
        archive_records(tint_archives, root, "tint", "tint")
        + archive_records(abseil_archives, root, "abseil", "tint")
        + archive_records(spirv_archives, root, "spirv", "tint")
    )
    shader_receipt, tint_receipt = build_receipt_payloads(
        pins,
        args.jobs,
        sources,
        diffs,
        patch_hashes,
        effective_cmake_flags,
        build_script_sha256,
        shader_records,
        tint_records,
        probe_js,
        probe_wasm,
    )
    write_receipts(root, shader_receipt, tint_receipt)


if __name__ == "__main__":
    main()
