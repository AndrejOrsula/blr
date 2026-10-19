#!/usr/bin/env python3
"""Write the GUI bridge attestation for a standard bridge archive and receipt.

The GUI configure step accepts the standard bridge archive only with an attestation that binds it
and its current receipt to the exact Emscripten SDK, Rust revision and maintained bridge recipe,
and to the environment adapter that selected the bridge build's private Emscripten cache.
`build-gui-bridge.sh` verifies the SDK, runs the bridge recipe through that adapter and then calls
this writer; `verify-toolchain.py` checks the result during GUI configure and build.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import runpy
import sys
from pathlib import Path

GUI_ROOT = Path(__file__).resolve().parent
RUNTIME_ROOT = GUI_ROOT.parent
TOOLCHAIN = runpy.run_path(str(GUI_ROOT / "verify-toolchain.py"))
PINS = TOOLCHAIN["PINS"]


def fail(message: str) -> "NoReturn":
    raise SystemExit(f"write-bridge-attestation.py: {message}")


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def existing(path: Path, label: str, *, directory: bool) -> Path:
    if not path.is_absolute():
        fail(f"--{label} must be absolute")
    resolved = path.resolve(strict=True)
    if directory and not resolved.is_dir():
        fail(f"--{label} is not a directory: {path}")
    if not directory and not resolved.is_file():
        fail(f"--{label} is not a regular file: {path}")
    return resolved


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--rust-root", type=Path, required=True)
    parser.add_argument("--emsdk", type=Path, required=True)
    parser.add_argument("--adapter", type=Path, required=True)
    parser.add_argument("--bridge-em-cache", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()

    archive = existing(args.archive, "archive", directory=False)
    receipt = existing(args.receipt, "receipt", directory=False)
    rust_root = existing(args.rust_root, "rust-root", directory=True)
    emsdk = existing(args.emsdk, "emsdk", directory=True)
    adapter = existing(args.adapter, "adapter", directory=False)
    bridge_cache = existing(args.bridge_em_cache, "bridge-em-cache", directory=True)
    output = args.output
    if not output.is_absolute() or output.exists() or output.is_symlink():
        fail("--output must be an absent absolute path")

    # The receipt must describe this archive and the current production source closure.
    TOOLCHAIN["verify_bridge_receipt"](archive, receipt, rust_root, emsdk)
    sdk_cache = (emsdk / "upstream/emscripten/cache").resolve(strict=True)
    if (
        bridge_cache == sdk_cache
        or bridge_cache in sdk_cache.parents
        or sdk_cache in bridge_cache.parents
    ):
        fail("the bridge Emscripten cache overlaps the pinned SDK cache")

    em = PINS["emscripten"]
    payload = {
        "schema": "blr-gui-bridge-wasm-build-attestation-v1",
        "archive": {
            "path": str(archive),
            "size": archive.stat().st_size,
            "sha256": sha(archive),
        },
        "rust_commit": PINS["rust"]["rustc_commit"],
        "maintained_recipe_sha256": sha(RUNTIME_ROOT / "build-bridge-staticlib.sh"),
        "emsdk": {
            "path": str(emsdk),
            "source_commit": em["emsdk_source_commit"],
            "resolved_sdk_commit": em["resolved_sdk_commit"],
            "llvm_commit": em["llvm_commit"],
            "activation_config_sha256": em["activation_config_sha256"],
            "upstream_tree_sha256": em["distribution_tree_sha256"]["upstream"],
            "node_tree_sha256": em["distribution_tree_sha256"]["node"],
        },
        "recipe_receipt": {"path": str(receipt), "sha256": sha(receipt)},
        "environment_adapter": {"path": str(adapter), "sha256": sha(adapter)},
        "private_emscripten_cache": str(bridge_cache),
    }
    adapter_lines = adapter.read_text(encoding="utf-8").splitlines()
    sources = [
        index
        for index, line in enumerate(adapter_lines)
        if str(emsdk / "emsdk_env.sh") in line and "source" in line
    ]
    exports = [
        index
        for index, line in enumerate(adapter_lines)
        if str(bridge_cache) in line and "EM_CACHE" in line and "export" in line
    ]
    if not sources or not exports or exports[0] <= sources[0]:
        fail(
            "the adapter must source the SDK and then export the bridge Emscripten cache"
        )

    old_umask = os.umask(0o077)
    try:
        with output.open("x", encoding="utf-8") as stream:
            json.dump(payload, stream, indent=2)
            stream.write("\n")
    finally:
        os.umask(old_umask)
    print(
        f"GUI_BRIDGE_ATTESTATION_OK archive_sha256={payload['archive']['sha256']} output={output}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
