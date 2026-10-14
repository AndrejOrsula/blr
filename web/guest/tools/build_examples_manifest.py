#!/usr/bin/env python3
"""Generate the source-bearing manifest consumed by the browser example picker.

Command parity fixtures come from `tests/check_examples.py`, which compiles each
current Rust source and parses its emitted scene-command record.
"""

import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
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

manifest = {
    "schema": "blr-rust-demo-examples-v1",
    "languages": ["rust", "python"],
    "helperModule": "blr_demo.rs",
    "helperSha256": hashlib.sha256((ROOT / "blr_demo.rs").read_bytes()).hexdigest(),
    "compilerTarget": "wasm32-wasip1",
    "runtimeRequirement": (
        "A compatible demo scene-command bridge in Blender 5.2.0; this is not the native blr API."
    ),
    "examples": [
        {
            "id": example_id,
            "title": title,
            "description": description,
            "source": (ROOT / "examples" / f"{example_id}.rs").read_text(
                encoding="utf-8"
            ),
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
