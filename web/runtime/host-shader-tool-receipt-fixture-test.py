#!/usr/bin/env python3
"""Exercise the static host shader producer receipt verifier."""

from __future__ import annotations

import copy
import hashlib
import importlib.util
import json
import pathlib
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location(
    "blr_runtime_verifier", HERE / "verify-dependencies.py"
)
if not spec or not spec.loader:
    raise SystemExit("could not load runtime verifier")
verifier = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verifier)


def digest(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-host-shader-receipt-") as raw:
        root = pathlib.Path(raw)
        tool = root / "shader_tool"
        receipt_path = root / "receipt.json"
        tool.write_bytes(b"pinned static shader tool fixture")
        compiler = {
            "path": "/usr/bin/g++-14",
            "version": "g++-14 (fixture) 14.0.0",
            "sha256": "a" * 64,
        }
        pins = {
            "host_tools": {
                "shader_compiler": compiler,
                "shader_tool": {"sha256": digest(tool)},
            }
        }
        source_revision = "02f0899d78e374b63e7181d9061e1f7ab03419cc"
        build_script_sha = "b" * 64
        baseline = {
            "schema": "blr-host-shader-tool-v1",
            "output": {"size": tool.stat().st_size, "sha256": digest(tool)},
            "source_revision": source_revision,
            "build_script_sha256": build_script_sha,
            "compiler_path": compiler["path"],
            "compiler_version": compiler["version"],
            "compiler_sha256": compiler["sha256"],
        }

        def verify(
            receipt: dict,
            tool_bytes: bytes = b"pinned static shader tool fixture",
            pin_set: dict | None = None,
        ) -> None:
            tool.write_bytes(tool_bytes)
            receipt_path.write_text(json.dumps(receipt), encoding="utf-8")
            verifier.verify_host_shader_tool_receipt(
                receipt_path,
                tool,
                source_revision,
                pin_set if pin_set is not None else pins,
                build_script_sha,
            )

        verify(copy.deepcopy(baseline))
        failures = (
            ("source revision", {"source_revision": "0" * 40}, None, None),
            ("producer script", {"build_script_sha256": "c" * 64}, None, None),
            ("compiler path", {"compiler_path": "/tmp/g++"}, None, None),
            ("compiler version", {"compiler_version": "g++ 13"}, None, None),
            ("compiler digest", {"compiler_sha256": "d" * 64}, None, None),
            ("artifact digest", {}, b"altered tool bytes", None),
            (
                "artifact pin",
                {},
                None,
                {
                    "host_tools": {
                        **pins["host_tools"],
                        "shader_tool": {"sha256": "e" * 64},
                    }
                },
            ),
        )
        for name, mutation, tool_bytes, pin_set in failures:
            receipt = copy.deepcopy(baseline)
            receipt.update(mutation)
            try:
                verify(
                    receipt, tool_bytes or b"pinned static shader tool fixture", pin_set
                )
            except SystemExit:
                continue
            raise SystemExit(f"host shader receipt accepted altered {name}")
        print("HOST_SHADER_RECEIPT_FIXTURE_OK")


if __name__ == "__main__":
    main()
