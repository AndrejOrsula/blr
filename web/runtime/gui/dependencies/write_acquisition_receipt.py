#!/usr/bin/env python3
"""Write a relocation-safe record for the exact private dependency source inputs."""

import argparse
import hashlib
import json
import subprocess
from pathlib import Path


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def digest_bytes(value):
    return hashlib.sha256(value).hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--recipe", type=Path, required=True)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    pins = json.loads((args.recipe / "pins.json").read_text(encoding="utf-8"))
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
    if actual != expected:
        raise SystemExit("source revisions differ from pins")
    diff_hashes = {}
    for name in ("shaderc", "dawn_tint"):
        diff_hashes[name] = digest_bytes(
            subprocess.check_output(
                ["git", "-C", str(sources[name]), "diff", "--binary"]
            )
        )
        changed = run(
            "git", "-C", str(sources[name]), "diff", "--name-only"
        ).splitlines()
        required = {
            "shaderc": ["CMakeLists.txt", "third_party/CMakeLists.txt"],
            "dawn_tint": [
                "third_party/CMakeLists.txt",
                "tools/fetch_dawn_dependencies.py",
                "src/tint/utils/ice/ice.cc",
                "src/tint/utils/ice/ice.h",
            ],
        }[name]
        if sorted(changed) != sorted(required):
            raise SystemExit(f"unexpected source diff paths in {name}: {changed}")
    patcher = args.recipe / "patch_sources.py"
    patches = {patcher.name: hashlib.sha256(patcher.read_bytes()).hexdigest()}
    receipt = {
        "schema": "blr-gui-shader-acquisition-v1",
        "qualification": pins["qualification"],
        "source_pins": actual,
        "patch_sha256": patches,
        "source_diff_sha256": diff_hashes,
    }
    out = root / "acquisition.json"
    out.write_text(
        json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    out.chmod(0o600)


if __name__ == "__main__":
    main()
