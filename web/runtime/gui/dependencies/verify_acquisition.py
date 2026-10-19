#!/usr/bin/env python3
"""Fail closed if exact source pins, patch bytes, or patched source state drifted."""

import argparse
import hashlib
import json
import subprocess
from pathlib import Path


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def sha_bytes(data):
    return hashlib.sha256(data).hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--recipe", type=Path, required=True)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    recipe = args.recipe.resolve(strict=True)
    pins = json.loads((recipe / "pins.json").read_text(encoding="utf-8"))
    receipt = json.loads((root / "acquisition.json").read_text(encoding="utf-8"))
    if receipt.get("schema") != "blr-gui-shader-acquisition-v1":
        raise SystemExit("unsupported shader-source acquisition receipt")
    sources = {
        "shaderc": root / "shaderc-unified/source/shaderc",
        "glslang": root / "shaderc-unified/source/glslang",
        "dawn_tint": root / "tint/deps/src/dawn",
        "abseil_cpp": root / "tint/deps/src/dawn/third_party/abseil-cpp",
        "spirv_headers": root / "tint/deps/src/dawn/third_party/spirv-headers/src",
        "spirv_tools": root / "tint/deps/src/dawn/third_party/spirv-tools/src",
    }
    expected = {
        "shaderc": pins["shaderc"]["revision"],
        "glslang": pins["glslang"]["revision"],
        "dawn_tint": pins["dawn_tint"]["revision"],
        "abseil_cpp": pins["abseil_cpp"]["revision"],
        "spirv_headers": pins["spirv_headers"]["revision"],
        "spirv_tools": pins["spirv_tools"]["revision"],
    }
    actual = {
        name: run("git", "-C", str(path), "rev-parse", "HEAD")
        for name, path in sources.items()
    }
    if actual != expected or receipt.get("source_pins") != expected:
        raise SystemExit("source revision differs from exact pins/acquisition receipt")
    patcher = recipe / "patch_sources.py"
    patch_hashes = {patcher.name: hashlib.sha256(patcher.read_bytes()).hexdigest()}
    if receipt.get("patch_sha256") != patch_hashes:
        raise SystemExit("patch bytes differ from acquisition receipt")
    expected_paths = {
        "shaderc": ["CMakeLists.txt", "third_party/CMakeLists.txt"],
        "dawn_tint": [
            "src/tint/utils/ice/ice.cc",
            "src/tint/utils/ice/ice.h",
            "third_party/CMakeLists.txt",
            "tools/fetch_dawn_dependencies.py",
        ],
    }
    diff_hashes = {}
    for name in ("shaderc", "dawn_tint"):
        path = sources[name]
        changed = run("git", "-C", str(path), "diff", "--name-only").splitlines()
        if sorted(changed) != sorted(expected_paths[name]):
            raise SystemExit(f"unexpected patched source paths: {name}: {changed}")
        if run("git", "-C", str(path), "diff", "--check"):
            raise SystemExit(f"whitespace errors in patched source: {name}")
        diff = subprocess.check_output(["git", "-C", str(path), "diff", "--binary"])
        diff_hashes[name] = sha_bytes(diff)
    if receipt.get("source_diff_sha256") != diff_hashes:
        raise SystemExit("patched source bytes differ from acquisition receipt")
    print("GUI_SHADER_ACQUISITION_OK exact_sources=6 maintained_patches=4")


if __name__ == "__main__":
    main()
