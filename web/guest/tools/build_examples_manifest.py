#!/usr/bin/env python3
"""Generate the source-bearing manifest consumed by the browser example picker.

Command parity fixtures come from `tests/check_examples.py`, which compiles each
current Rust source and parses its emitted scene-command record.
"""

import hashlib
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LIBRARY = ROOT / "libblr.rlib"
RECEIPT = ROOT / "libblr.build.json"
BUILDER = ROOT / "tools" / "build_authoring_library.mjs"
RUSTC_ASSET_SHA256 = "10f06919521c61f177b432ae7fd08cc3d4547efc3b13c2f547560fb53cf05ca6"
SYSROOT_ASSET_SHA256 = (
    "bf29ba33cbf6267c10a1c1838edfff76d19750287159adfa08ab308db922bfdb"
)

EXAMPLES = [
    (
        "tower",
        "Layered tower",
        "Build a colorful seven-floor tower, foundation, and segmented roof with a loop.",
    ),
    (
        "orbiting_ring",
        "Orbiting ring",
        "Arrange eight moons around a star and a tilted torus using angles and trigonometry.",
    ),
    (
        "mixed_primitives",
        "Mixed primitives",
        "Compare all six supported primitive recipes, including a cone frustum.",
    ),
    (
        "procedural_heightfield",
        "Procedural heightfield",
        "Generate an 8 by 8 wave-shaped field from bounded colored cube tiles.",
    ),
]


def authoring_library():
    if not BUILDER.is_file():
        raise SystemExit(f"missing authoring library checker: {BUILDER}")
    if not RECEIPT.is_file() or not LIBRARY.is_file():
        raise SystemExit(
            "authoring library and build receipt are required before manifest generation"
        )
    checked = subprocess.run(
        ["node", str(BUILDER), "--check"],
        cwd=ROOT.parent.parent,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    if checked.returncode != 0:
        raise SystemExit(
            "authoring library check failed:\n" + checked.stdout + checked.stderr
        )
    receipt = json.loads(RECEIPT.read_text(encoding="utf-8"))
    if receipt.get("schema") != "blr-browser-authoring-library-v1":
        raise SystemExit("authoring library receipt has an unsupported schema")
    compiler = receipt.get("compiler")
    output = receipt.get("output")
    inputs = receipt.get("inputs")
    if (
        not isinstance(compiler, dict)
        or not isinstance(output, dict)
        or not isinstance(inputs, list)
    ):
        raise SystemExit("authoring library receipt is incomplete")
    if compiler != {
        "version": "rustc 1.83.0-dev",
        "target": "wasm32-wasip1",
        "rustcAssetSha256": RUSTC_ASSET_SHA256,
        "sysrootAssetSha256": SYSROOT_ASSET_SHA256,
    }:
        raise SystemExit(
            "authoring library compiler identity differs from the pinned browser toolchain"
        )
    library_bytes = LIBRARY.stat().st_size
    if (
        output.get("file") != "libblr.rlib"
        or not isinstance(output.get("bytes"), int)
        or isinstance(output.get("bytes"), bool)
        or output["bytes"] <= 0
        or output["bytes"] > 16 * 1024 * 1024
        or output["bytes"] != library_bytes
        or not isinstance(output.get("sha256"), str)
        or not re.fullmatch(r"[a-f0-9]{64}", output["sha256"])
    ):
        raise SystemExit(
            "authoring library output identity differs from the built rlib"
        )
    if output["sha256"] != hashlib.sha256(LIBRARY.read_bytes()).hexdigest():
        raise SystemExit("authoring library digest differs from its build receipt")
    seen_inputs = set()
    for item in inputs:
        if (
            not isinstance(item, dict)
            or not isinstance(item.get("path"), str)
            or item["path"] in seen_inputs
            or not isinstance(item.get("size"), int)
            or isinstance(item.get("size"), bool)
            or item["size"] < 0
            or not isinstance(item.get("sha256"), str)
            or not re.fullmatch(r"[a-f0-9]{64}", item["sha256"])
        ):
            raise SystemExit(
                "authoring library receipt contains invalid source input identity"
            )
        seen_inputs.add(item["path"])
    if not inputs:
        raise SystemExit("authoring library receipt has no pinned source inputs")
    return {
        "file": output["file"],
        "bytes": output["bytes"],
        "sha256": output["sha256"],
        "compilerVersion": compiler["version"],
        "target": compiler["target"],
        "rustcAssetSha256": compiler["rustcAssetSha256"],
        "sysrootAssetSha256": compiler["sysrootAssetSha256"],
    }


manifest = {
    "schema": "blr-rust-demo-examples-v2",
    "languages": ["rust", "python"],
    "helperModule": "blr_demo.rs",
    "helperSha256": hashlib.sha256((ROOT / "blr_demo.rs").read_bytes()).hexdigest(),
    "compilerTarget": "wasm32-wasip1",
    "authoringLibrary": authoring_library(),
    "runtimeRequirement": (
        "Rust examples use blr::domain scene recipes through the browser scene-command adapter; "
        "native Blender SessionAccess and the full native blr API are unavailable in the guest."
    ),
    "examples": [
        {
            "id": example_id,
            "title": title,
            "description": description,
            "source": (ROOT / "examples" / f"{example_id}.rs").read_text(
                encoding="utf-8"
            ),
            "rustEntryPoint": "scene",
            "pythonSource": (ROOT / "examples" / f"{example_id}.py").read_text(
                encoding="utf-8"
            ),
        }
        for example_id, title, description in EXAMPLES
    ],
}
(ROOT / "examples.json").write_text(
    json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
)
