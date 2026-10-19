#!/usr/bin/env python3
"""Read-only validation of the exact maintained Emscripten SDK distribution."""

import argparse
import hashlib
import json
import runpy
import subprocess
from pathlib import Path

GUI_ROOT = Path(__file__).resolve().parents[1]
RUNTIME_ROOT = GUI_ROOT.parent
GUI_PINS = json.loads((GUI_ROOT / "pins.json").read_text(encoding="utf-8"))
COMMON_PINS = json.loads((RUNTIME_ROOT / "pins.json").read_text(encoding="utf-8"))
TOOLS = runpy.run_path(str(RUNTIME_ROOT / "verify-dependencies.py"))


def fail(message):
    raise SystemExit(message)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--emsdk", type=Path, required=True)
    args = parser.parse_args()
    if not args.emsdk.is_absolute():
        fail("emsdk path must be absolute")
    emsdk = args.emsdk.resolve(strict=True)
    expected = COMMON_PINS["emscripten"]
    gui_expected = GUI_PINS["emscripten"]
    for name in (
        "emsdk_source_commit",
        "resolved_sdk_commit",
        "emcc_version",
        "node_version",
    ):
        if gui_expected[name] != expected[name]:
            fail(f"GUI and headless Emscripten pins disagree: {name}")
    if (
        subprocess.check_output(
            ["git", "-C", str(emsdk), "rev-parse", "HEAD"], text=True
        ).strip()
        != expected["emsdk_source_commit"]
    ):
        fail("Emscripten source commit differs from exact headless pin")
    resolved = (emsdk / "upstream/.emsdk_version").read_text(encoding="utf-8").strip()
    if resolved != f"releases-{expected['resolved_sdk_commit']}-64bit":
        fail("resolved Emscripten SDK revision differs from exact pin")
    if sha(emsdk / ".emscripten") != expected["activation_config_sha256"]:
        fail("Emscripten activation config bytes differ from exact pin")
    for relative, key in (
        ("upstream/emscripten/emcc.py", "emcc_py"),
        ("upstream/bin/clang", "clang"),
        ("upstream/bin/wasm-ld", "wasm_ld"),
        ("node/22.16.0_64bit/bin/node", "node"),
    ):
        if sha(emsdk / relative) != expected["tool_sha256"][key]:
            fail(f"Emscripten tool differs from exact pin: {relative}")
    for relative in ("upstream", "node/22.16.0_64bit"):
        actual = TOOLS["tree_sha256"](emsdk / relative, distribution=True)
        if (
            actual
            != expected["distribution_tree_sha256"][
                "upstream" if relative == "upstream" else "node"
            ]
        ):
            fail(f"Emscripten {relative} tree differs from exact pin")
    print(
        "GUI_SHADER_EMSDK_OK source=exact resolved_sdk=exact upstream_tree=exact node_tree=exact"
    )


if __name__ == "__main__":
    main()
