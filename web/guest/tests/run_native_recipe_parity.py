#!/usr/bin/env python3
"""Run the four exact shared Rust/Python examples in separate native Blender processes."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
EXAMPLES = (
    ("mixed_primitives", 7),
    ("orbiting_ring", 10),
    ("procedural_heightfield", 64),
    ("tower", 9),
)
POSITION_TOLERANCE = 1.0e-5
TRANSFORM_TOLERANCE = 1.0e-6
COLOR_TOLERANCE = 1.0e-7


def source_inputs() -> list[Path]:
    paths = [
        ROOT / "Cargo.toml",
        ROOT / "Cargo.lock",
        ROOT / "crates/blr/Cargo.toml",
        ROOT / "crates/blr/build.rs",
        ROOT / "crates/blr_sys/Cargo.toml",
        ROOT / "crates/blr_sys/build.rs",
        ROOT / "crates/blr_sys/generated/blr.rs",
        ROOT / "web/bridge/Cargo.toml",
        ROOT / "web/bridge/Cargo.lock",
        ROOT / "web/guest/tests/run_native_recipe_parity.py",
    ]
    for tree in (
        ROOT / "crates/blr/src",
        ROOT / "crates/blr_sys/src",
        ROOT / "web/bridge/src",
    ):
        paths.extend(path for path in tree.rglob("*.rs") if path.is_file())
    for tree in (ROOT / "web/bridge/examples", ROOT / "web/guest/examples"):
        paths.extend(
            path
            for path in tree.iterdir()
            if path.is_file() and path.suffix in {".rs", ".py"}
        )
    return sorted(set(paths))


def finite_number(value: Any) -> bool:
    """Accept only a finite number: `json.loads` admits NaN/Infinity and `bool` is an `int`."""
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(value)
    )


def integer(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def run_logged(command: list[str], *, cwd: Path, env: dict[str, str], log: Path) -> int:
    with log.open("wb") as output:
        process = subprocess.run(
            command, cwd=cwd, env=env, stdout=output, stderr=subprocess.STDOUT
        )
    log.with_suffix(log.suffix + ".exit").write_text(
        f"{process.returncode}\n", encoding="ascii"
    )
    return process.returncode


def runtime_identity(python: Path, output: Path, env: dict[str, str]) -> dict[str, Any]:
    script = (
        "import bpy, hashlib, json, pathlib, sys\n"
        "path = pathlib.Path(sys.executable).resolve()\n"
        "print(json.dumps({\n"
        " 'python': sys.version, 'python_executable': str(path),\n"
        " 'python_sha256': hashlib.sha256(path.read_bytes()).hexdigest(),\n"
        " 'blender_version': list(bpy.app.version),\n"
        " 'blender_build_hash': str(bpy.app.build_hash),\n"
        " 'blender_build_branch': str(bpy.app.build_branch),\n"
        "}, sort_keys=True))\n"
    )
    result = subprocess.run(
        [str(python), "-c", script],
        cwd=ROOT,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    (output / "runtime-identity.log").write_text(result.stdout, encoding="utf-8")
    (output / "runtime-identity.exit").write_text(
        f"{result.returncode}\n", encoding="ascii"
    )
    if result.returncode:
        raise RuntimeError(
            f"runtime identity probe exited {result.returncode}; see runtime-identity.log"
        )
    try:
        identity = json.loads(result.stdout.strip().splitlines()[-1])
    except (IndexError, json.JSONDecodeError) as error:
        raise RuntimeError(
            f"runtime identity probe emitted no JSON: {error}"
        ) from error
    if identity["blender_version"] != [5, 3, 0]:
        raise RuntimeError(
            f"requires Blender 5.3.0; found {identity['blender_version']}"
        )
    if Path(identity["python_executable"]) != python.resolve():
        raise RuntimeError(
            "PYO3_PYTHON and sys.executable resolve to different interpreter paths"
        )
    return identity


def validate_evidence(
    path: Path, example_id: str, expected_objects: int
) -> dict[str, Any]:
    evidence = json.loads(path.read_text(encoding="utf-8"))
    if evidence.get("schema") != "blr-native-recipe-parity-v1":
        raise RuntimeError(f"{example_id}: missing native parity evidence schema")
    if evidence.get("example_id") != example_id or evidence.get("blender_version") != [
        5,
        3,
        0,
    ]:
        raise RuntimeError(f"{example_id}: evidence identity/version mismatch")
    native = evidence.get("native", {}).get("objects", [])
    python = evidence.get("python", {}).get("objects", [])
    if len(native) != expected_objects or len(python) != expected_objects:
        raise RuntimeError(
            f"{example_id}: expected {expected_objects} captured objects"
        )
    for index, (rust_object, python_object) in enumerate(
        zip(native, python, strict=True)
    ):
        if not rust_object.get("name") or rust_object["name"] != python_object.get(
            "name"
        ):
            raise RuntimeError(f"{example_id}: captured object {index} name mismatch")
        for capture in (rust_object, python_object):
            if len(capture.get("color", [])) != 4:
                raise RuntimeError(
                    f"{example_id}: object {index} lacks actual object.color metadata"
                )
            if any(
                len(capture.get(field, [])) != 3
                for field in ("location", "rotation", "scale")
            ):
                raise RuntimeError(
                    f"{example_id}: object {index} lacks transform capture"
                )
            if not all(
                finite_number(value)
                for field in ("color", "location", "rotation", "scale")
                for value in capture[field]
            ):
                raise RuntimeError(
                    f"{example_id}: object {index} has non-finite color or transform values"
                )
            positions = capture.get("positions", [])
            triangles = capture.get("triangles", [])
            if not positions or not triangles:
                raise RuntimeError(
                    f"{example_id}: object {index} lacks Blender mesh snapshot geometry"
                )
            if any(len(point) != 3 for point in positions) or any(
                len(triangle) != 3 for triangle in triangles
            ):
                raise RuntimeError(
                    f"{example_id}: object {index} has malformed geometry arrays"
                )
            if not all(
                finite_number(value) for point in positions for value in point
            ) or not all(
                integer(value) and 0 <= value < len(positions)
                for triangle in triangles
                for value in triangle
            ):
                raise RuntimeError(
                    f"{example_id}: object {index} has non-finite positions or invalid triangle indices"
                )
    parity = evidence.get("parity", {})
    for metric, tolerance in (
        ("max_position_delta", POSITION_TOLERANCE),
        ("max_transform_delta", TRANSFORM_TOLERANCE),
        ("max_color_delta", COLOR_TOLERANCE),
    ):
        value = parity.get(metric)
        # Reject NaN before comparing: `NaN > tolerance` is false, so it would pass as in-bounds.
        if not finite_number(value) or value < 0:
            raise RuntimeError(
                f"{example_id}: {metric} {value!r} is not a finite non-negative delta"
            )
        if value > tolerance:
            raise RuntimeError(f"{example_id}: {metric} {value!r} exceeds {tolerance}")
    if not all(
        integer(parity.get(count)) and parity[count] > 0
        for count in ("vertices", "triangles")
    ):
        raise RuntimeError(f"{example_id}: parity did not compare actual geometry")
    return {
        "example_id": example_id,
        "objects": expected_objects,
        "vertices": parity["vertices"],
        "triangles": parity["triangles"],
        "max_position_delta": parity["max_position_delta"],
        "max_transform_delta": parity["max_transform_delta"],
        "max_color_delta": parity["max_color_delta"],
        "evidence_file": path.name,
        "evidence_sha256": sha256(path),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", required=True, type=Path)
    options = parser.parse_args()
    output = options.output_dir.resolve()
    if output.exists() and any(output.iterdir()):
        parser.error(f"output directory must be empty: {output}")
    output.mkdir(parents=True, exist_ok=True)

    python_value = os.environ.get("PYO3_PYTHON")
    if not python_value:
        parser.error("PYO3_PYTHON must name Blender 5.3.0's embedded Python")
    python = Path(python_value)
    if not python.is_file() or not os.access(python, os.X_OK):
        parser.error(f"PYO3_PYTHON is not an executable file: {python}")
    cargo_runner = os.environ.get("BLR_CARGO_RUNNER") or shutil.which("cargo")
    if cargo_runner is None:
        parser.error("cargo or BLR_CARGO_RUNNER is required")
    rustc_runner = os.environ.get("BLR_RUSTC_RUNNER")
    if rustc_runner is None:
        rustc_runner = shutil.which("rustc")
    if rustc_runner is None:
        parser.error("rustc or BLR_RUSTC_RUNNER is required")

    env = os.environ.copy()
    env["PYO3_PYTHON"] = str(python.resolve())
    runtime = runtime_identity(python, output, env)
    rustc_result = subprocess.run(
        [rustc_runner, "--version"],
        cwd=ROOT,
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    rustc = rustc_result.stdout.strip()
    (output / "rustc-version.stdout").write_text(rustc + "\n", encoding="utf-8")
    if "1.92.0" not in rustc:
        raise RuntimeError(
            f"native parity requires the bridge's pinned Rust 1.92.0; found {rustc}"
        )

    inputs = {
        path.relative_to(ROOT).as_posix(): sha256(path) for path in source_inputs()
    }
    build_log = output / "build.log"
    build_command = [
        cargo_runner,
        "rustc",
        "--manifest-path",
        "web/bridge/Cargo.toml",
        "--offline",
        "--locked",
        "--example",
        "recipe_parity",
        "--",
        "-C",
        "link-arg=-no-pie",
        "-C",
        "link-arg=-Wl,--export-dynamic",
    ]
    build_exit = run_logged(build_command, cwd=ROOT, env=env, log=build_log)
    if build_exit != 0:
        raise RuntimeError(
            f"recipe_parity native build exited {build_exit}; see {build_log}"
        )
    target_dir = Path(env.get("CARGO_TARGET_DIR", ROOT / "web/bridge/target"))
    executable = target_dir / "debug/examples/recipe_parity"
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise RuntimeError(
            f"Cargo reported success but native executable is missing: {executable}"
        )

    rows: list[dict[str, Any]] = []
    for example_id, expected_objects in EXAMPLES:
        evidence = output / f"{example_id}.json"
        log = output / f"{example_id}.log"
        command = [
            str(executable),
            "--example",
            example_id,
            "--output-file",
            str(evidence),
        ]
        exit_code = run_logged(command, cwd=ROOT, env=env, log=log)
        if exit_code != 0:
            raise RuntimeError(
                f"{example_id}: native Blender process exited {exit_code}; see {log}"
            )
        row = validate_evidence(evidence, example_id, expected_objects)
        row["argv"] = command
        row["direct_exit"] = exit_code
        row["log_file"] = log.name
        row["log_sha256"] = sha256(log)
        rows.append(row)

    marker = {
        "schema": "blr-native-recipe-parity-matrix-v1",
        "complete": True,
        "runtime": runtime,
        "rustc": rustc,
        "runtime_image": os.environ.get("BLR_NATIVE_RUNTIME_IMAGE"),
        "build": {
            "argv": build_command,
            "direct_exit": build_exit,
            "log_file": build_log.name,
            "log_sha256": sha256(build_log),
            "executable_sha256": sha256(executable),
        },
        "build_environment": {
            name: env.get(name)
            for name in (
                "PYO3_PYTHON",
                "CARGO_HOME",
                "CARGO_TARGET_DIR",
                "RUSTFLAGS",
                "BLR_SYS_PYLIB_DIR",
                "BLR_SYS_EMBED_NOPIE",
            )
        },
        "inputs_sha256": inputs,
        "examples": rows,
    }
    marker_path = output / "completion.json"
    marker_path.write_text(
        json.dumps(marker, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(
        "BLR_NATIVE_RECIPE_PARITY_MATRIX_COMPLETE "
        f"examples={len(rows)} evidence={marker_path}"
    )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"native recipe parity failed: {error}", file=sys.stderr)
        raise SystemExit(1) from error
