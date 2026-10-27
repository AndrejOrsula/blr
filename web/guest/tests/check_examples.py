#!/usr/bin/env python3
"""Compile, run and strictly inspect each std-only Rust scene example."""

import argparse
import copy
import hashlib
import json
import math
import os
import re
import shlex
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PREFIX = "BLR_SCENE_COMMANDS "
# BEGIN GENERATED: protocol limits from web/protocol/spec.json (web/build/protocol-limits.mjs)
LIMITS = {"text": 262_144, "objects": 64, "vertices": 100_000, "triangles": 200_000}
# END GENERATED: protocol limits
RUSTC = shlex.split(os.environ.get("RUSTC", "rustc"))


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise AssertionError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def reject_constant(value):
    raise AssertionError(f"non-JSON numeric constant: {value}")


def finite_number(value):
    """Accept only a finite JSON number; `bool` is an `int` subclass, so reject it explicitly."""
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(value)
    )


def float32(value):
    """Round like `Math.fround` and the bridge's `f32` fields; overflow becomes infinity."""
    try:
        return struct.unpack("<f", struct.pack("<f", value))[0]
    except OverflowError:
        return math.copysign(math.inf, value)


def count_in(value, low, high):
    """Accept only an integer segment or ring count in `low..=high`; never `bool` or `3.5`."""
    return (
        isinstance(value, int) and not isinstance(value, bool) and low <= value <= high
    )


def parse_record(output, label):
    records = [
        line[len(PREFIX) :] for line in output.splitlines() if line.startswith(PREFIX)
    ]
    assert (
        len(records) == 1
    ), f"{label}: expected one command record; got {len(records)}"
    encoded = records[0]
    assert (
        len(encoded.encode("utf-8")) <= LIMITS["text"]
    ), f"{label}: command text limit"
    command = json.loads(
        encoded, object_pairs_hook=strict_object, parse_constant=reject_constant
    )
    return validate_command(command, label)


def validate_command(command, label):
    assert set(command) == {"schema", "objects"}, f"{label}: command keys"
    assert command["schema"] == "blr-scene-commands-v1", f"{label}: schema"
    objects = command["objects"]
    assert (
        isinstance(objects, list) and len(objects) <= LIMITS["objects"]
    ), f"{label}: object count"
    names = set()
    vertices = triangles = 0
    allowed = {
        "cube": {"size"},
        "plane": {"size"},
        "uv_sphere": {"radius", "segments", "ring_count"},
        "cylinder": {"radius", "depth", "segments"},
        "cone": {"radius1", "radius2", "depth", "segments"},
        "torus": {"major_radius", "minor_radius", "major_segments", "minor_segments"},
    }
    for obj in objects:
        required = {"kind", "name", "location", "rotation", "scale", "color"}
        assert required <= set(obj), f"{label}: required object fields"
        assert set(obj) - {
            "kind",
            "name",
            "location",
            "rotation",
            "scale",
            "color",
        } <= allowed.get(obj.get("kind"), set()), f"{label}: unexpected object fields"
        assert obj["kind"] in allowed, f"{label}: unknown kind"
        assert (
            obj["name"] and len(obj["name"].encode()) <= 128 and "\0" not in obj["name"]
        ), f"{label}: name bound"
        assert obj["name"] not in names, f"{label}: duplicate name"
        names.add(obj["name"])
        assert len(obj["location"]) == len(obj["rotation"]) == len(obj["scale"]) == 3
        assert len(obj["color"]) == 4
        numbers = obj["location"] + obj["rotation"] + obj["scale"] + obj["color"]
        assert all(
            finite_number(value) for value in numbers
        ), f"{label}: transform and color values must be finite numbers"
        assert all(
            abs(value) <= 1000
            for value in obj["location"] + obj["rotation"] + obj["scale"]
        )
        assert all(value != 0 for value in obj["scale"])
        assert all(0 <= float32(value) <= 1 for value in obj["color"])
        for field in allowed[obj["kind"]] - {
            "segments",
            "ring_count",
            "major_segments",
            "minor_segments",
            "radius2",
        }:
            if field in obj:
                assert (
                    finite_number(obj[field]) and 0 < obj[field] <= 1000
                ), f"{label}: {field} bound"
        if "radius2" in obj:
            assert (
                finite_number(obj["radius2"]) and 0 <= obj["radius2"] <= 1000
            ), f"{label}: radius2 bound"
        kind = obj["kind"]
        if kind == "cube":
            primitive_radius = obj.get("size", 1.0) * math.sqrt(3) / 2
            vertices += 8
            triangles += 12
        elif kind == "plane":
            primitive_radius = obj.get("size", 2.0) / math.sqrt(2)
            vertices += 4
            triangles += 2
        elif kind == "uv_sphere":
            s, r = obj.get("segments", 16), obj.get("ring_count", 8)
            assert count_in(s, 3, 64) and count_in(r, 3, 64), f"{label}: segment counts"
            primitive_radius = obj.get("radius", 1.0)
            vertices += s * r + 2
            triangles += 2 * s * r
        elif kind in ("cylinder", "cone"):
            s = obj.get("segments", 32)
            assert count_in(s, 3, 128), f"{label}: segment count"
            if kind == "cylinder":
                primitive_radius = math.hypot(
                    obj.get("radius", 1.0), obj.get("depth", 2.0) / 2
                )
                vertices += 2 * s
                triangles += 4 * s - 4
            elif obj.get("radius2", 0) > 0:
                primitive_radius = math.hypot(
                    max(obj.get("radius1", 1.0), obj["radius2"]),
                    obj.get("depth", 2.0) / 2,
                )
                vertices += 2 * s
                triangles += 4 * s - 4
            else:
                primitive_radius = math.hypot(
                    obj.get("radius1", 1.0), obj.get("depth", 2.0) / 2
                )
                vertices += s + 1
                triangles += 2 * s - 2
        elif kind == "torus":
            major, minor = obj.get("major_segments", 32), obj.get("minor_segments", 12)
            assert count_in(major, 3, 64) and count_in(
                minor, 3, 64
            ), f"{label}: segment counts"
            assert obj.get("minor_radius", 0.25) < obj.get("major_radius", 1.0)
            primitive_radius = obj.get("major_radius", 1.0) + obj.get(
                "minor_radius", 0.25
            )
            vertices += major * minor
            triangles += 2 * major * minor
        world_bound = max(
            abs(value) for value in obj["location"]
        ) + primitive_radius * max(abs(value) for value in obj["scale"])
        assert world_bound <= 1_000_000, f"{label}: transformed world bound"
        if kind == "cube":
            minimum_feature = obj.get("size", 1.0)
        elif kind == "plane":
            minimum_feature = obj.get("size", 2.0)
        elif kind == "uv_sphere":
            minimum_feature = obj.get("radius", 1.0)
        elif kind == "cylinder":
            minimum_feature = min(obj.get("radius", 1.0), obj.get("depth", 2.0))
        elif kind == "cone":
            minimum_feature = min(obj.get("radius1", 1.0), obj.get("depth", 2.0))
        else:
            minimum_feature = obj.get("minor_radius", 0.25)
        effective_feature = minimum_feature * min(abs(value) for value in obj["scale"])
        assert effective_feature >= 1.0e-4, f"{label}: minimum feature bound"
    assert vertices <= LIMITS["vertices"], f"{label}: vertex bound"
    assert triangles <= LIMITS["triangles"], f"{label}: triangle bound"
    return command


def run_rustc(source: Path, work: Path, name: str):
    shutil.copy2(ROOT / "blr_demo.rs", work / "blr_demo.rs")
    main = work / "main.rs"
    if source.resolve() != main.resolve():
        shutil.copy2(source, main)
    library = work / "libblr.rlib"
    helper_result = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--crate-name",
            "blr",
            "--crate-type=rlib",
            str(work / "blr_demo.rs"),
            "-o",
            str(library),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert (
        helper_result.returncode == 0
    ), f"{name} helper compile failed:\n{helper_result.stderr}"
    assert (
        "warning:" not in helper_result.stderr
    ), f"{name} helper emitted warnings:\n{helper_result.stderr}"
    binary = work / name
    compile_result = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--crate-name",
            name,
            str(main),
            "--extern",
            f"blr={library}",
            "-o",
            str(binary),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert (
        compile_result.returncode == 0
    ), f"{name} compile failed:\n{compile_result.stderr}"
    run_result = subprocess.run(
        [str(binary)],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert run_result.returncode == 0, f"{name} run failed:\n{run_result.stderr}"
    return run_result


def run_native_example(source: Path, work: Path, name: str):
    library = work / "libblr.rlib"
    adapter_result = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--crate-name",
            "blr",
            "--crate-type=rlib",
            str(ROOT / "adapter.rs"),
            "-o",
            str(library),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert (
        adapter_result.returncode == 0
    ), f"{name} browser adapter compile failed:\n{adapter_result.stderr}"
    assert (
        "warning:" not in adapter_result.stderr
    ), f"{name} browser adapter emitted warnings:\n{adapter_result.stderr}"
    example = work / "example.rs"
    shutil.copy2(source, example)
    runner = work / "runner.rs"
    runner.write_text(
        '#[path = "example.rs"]\n'
        "mod example;\n\n"
        "fn main() {\n"
        '    let recipe = example::scene().expect("scene recipe");\n'
        '    blr::browser::submit(&recipe).expect("browser adapter submission");\n'
        "}\n",
        encoding="utf-8",
    )
    binary = work / name
    compile_result = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--crate-name",
            name,
            str(runner),
            "--extern",
            f"blr={library}",
            "-o",
            str(binary),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert (
        compile_result.returncode == 0
    ), f"{name} compile failed:\n{compile_result.stderr}"
    assert (
        "warning:" not in compile_result.stderr
    ), f"{name} compile emitted warnings:\n{compile_result.stderr}"
    result = subprocess.run(
        [str(binary)],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert result.returncode == 0, f"{name} run failed:\n{result.stderr}"
    return result


def run_adapter_tests(work: Path):
    expected_tests = {
        "supported_primitives_keep_the_existing_v1_wire_shape",
        "adapter_rejects_settings_that_v1_cannot_represent",
        "default_counts_and_zero_cone_tip_keep_legacy_omission",
        "adapter_enforces_legacy_name_dimension_and_resource_bounds",
        "prior_legacy_helper_api_remains_available",
    }
    library = work / "libblr.rlib"
    helper = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--crate-name",
            "blr",
            "--crate-type=rlib",
            str(ROOT / "adapter.rs"),
            "-o",
            str(library),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert (
        helper.returncode == 0
    ), f"adapter test helper compile failed:\n{helper.stderr}"
    assert "warning:" not in helper.stderr, "adapter test helper emitted warnings"

    test_source = ROOT / "tests" / "adapter_test.rs"
    test_binary = work / "adapter_test"
    compile_result = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--test",
            "--crate-name",
            "adapter_test",
            str(test_source),
            "--extern",
            f"blr={library}",
            "-o",
            str(test_binary),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert compile_result.returncode == 0, (
        f"adapter test compile failed (exit {compile_result.returncode}):\n"
        f"{compile_result.stderr}"
    )
    assert "warning:" not in compile_result.stderr, "adapter tests emitted warnings"

    listing = subprocess.run(
        [str(test_binary), "--list"],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert listing.returncode == 0, f"adapter test listing failed:\n{listing.stderr}"
    listed_tests = {
        line.removesuffix(": test")
        for line in listing.stdout.splitlines()
        if line.endswith(": test")
    }
    assert listed_tests == expected_tests, (
        f"adapter test inventory changed: expected {sorted(expected_tests)}, "
        f"got {sorted(listed_tests)}"
    )
    assert re.search(
        r"\b5 tests, 0 benchmarks\b", listing.stdout
    ), f"adapter test listing count changed:\n{listing.stdout}"

    result = subprocess.run(
        [str(test_binary)],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert result.returncode == 0, (
        f"adapter tests failed (exit {result.returncode}):\n"
        f"{result.stdout}\n{result.stderr}"
    )
    for name in expected_tests:
        assert re.search(
            rf"^test {re.escape(name)} \.\.\. ok$", result.stdout, re.M
        ), f"adapter test did not execute and pass: {name}\n{result.stdout}"
    assert re.search(
        r"test result: ok\. 5 passed; 0 failed; 0 ignored;", result.stdout
    ), f"adapter test result count changed:\n{result.stdout}"
    print("PASS adapter tests: 5 named tests passed; 0 failed; 0 ignored")
    print(result.stdout, end="")

    failing_source = work / "adapter_test_with_failure.rs"
    failing_source.write_text(
        test_source.read_text(encoding="utf-8")
        + "\n#[test]\nfn deliberate_failure_reaches_runner() {\n"
        + '    panic!("BLR_ADAPTER_TEST_FAILURE_SENTINEL");\n}\n',
        encoding="utf-8",
    )
    failing_binary = work / "adapter_test_with_failure"
    failing_compile = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--test",
            "--crate-name",
            "adapter_test_with_failure",
            str(failing_source),
            "--extern",
            f"blr={library}",
            "-o",
            str(failing_binary),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert failing_compile.returncode == 0, (
        "deliberate failure fixture did not compile:\n" f"{failing_compile.stderr}"
    )
    failing_result = subprocess.run(
        [str(failing_binary), "--nocapture"],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    failure_output = f"{failing_result.stdout}\n{failing_result.stderr}"
    assert failing_result.returncode != 0, "deliberate failing test unexpectedly passed"
    assert (
        "BLR_ADAPTER_TEST_FAILURE_SENTINEL" in failure_output
    ), f"deliberate test did not execute its unique failure marker:\n{failure_output}"
    assert re.search(
        r"test result: FAILED\. 5 passed; 1 failed; 0 ignored;", failure_output
    ), f"deliberate failing test count changed:\n{failure_output}"
    print(
        "PASS adapter failure propagation: 5 passed; 1 failed; 0 ignored; marker observed"
    )
    print(failure_output, end="")


def check_source_diagnostic(work: Path):
    shutil.copy2(ROOT / "blr_demo.rs", work / "blr_demo.rs")
    library = work / "libblr.rlib"
    helper = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            "--crate-name",
            "blr",
            "--crate-type=rlib",
            str(work / "blr_demo.rs"),
            "-o",
            str(library),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert helper.returncode == 0, f"diagnostic helper compile failed:\n{helper.stderr}"
    source = work / "invalid.rs"
    source.write_text('fn main() {\n    let value: u32 = "bad";\n}\n', encoding="utf-8")
    result = subprocess.run(
        [
            *RUSTC,
            "--edition=2021",
            str(source),
            "--extern",
            f"blr={library}",
            "-o",
            str(work / "invalid"),
        ],
        cwd=work,
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert result.returncode != 0, "invalid source unexpectedly compiled"
    assert (
        "invalid.rs:2:" in result.stderr
    ), f"user diagnostic line changed:\n{result.stderr}"
    assert (
        "blr_demo.rs" not in result.stderr
    ), f"invalid source diagnostic points into helper:\n{result.stderr}"
    print("PASS invalid Rust source: user line preserved through external helper")


def normalized_object(obj):
    defaults = {
        "location": [0, 0, 0],
        "rotation": [0, 0, 0],
        "scale": [1, 1, 1],
        "color": [1, 1, 1, 1],
        "cube": {"size": 1},
        "plane": {"size": 2},
        "uv_sphere": {"radius": 1, "segments": 16, "ring_count": 8},
        "cylinder": {"radius": 1, "depth": 2, "segments": 32},
        "cone": {"radius1": 1, "radius2": 0, "depth": 2, "segments": 32},
        "torus": {
            "major_radius": 1,
            "minor_radius": 0.25,
            "major_segments": 32,
            "minor_segments": 12,
        },
    }
    result = dict(obj)
    for key in ("location", "rotation", "scale", "color"):
        result.setdefault(key, defaults[key])
    for key, value in defaults.get(obj.get("kind"), {}).items():
        result.setdefault(key, value)
    return result


def normalized_json(value):
    """Canonical representation for committed command parity fixtures."""
    return (
        json.dumps(
            value,
            ensure_ascii=False,
            sort_keys=True,
            separators=(",", ":"),
            allow_nan=False,
        )
        + "\n"
    )


def check_command_fixture(case_id, command, write_directory=None):
    """Compare valid v1 commands after filling only omitted protocol defaults."""
    fixture_path = ROOT.parent / "bridge" / "examples" / "commands" / f"{case_id}.json"
    generated = normalized_json(command)
    if write_directory is not None:
        write_directory.mkdir(parents=True, exist_ok=True)
        (write_directory / f"{case_id}.json").write_text(generated, encoding="utf-8")
        return

    assert (
        fixture_path.is_file()
    ), f"{case_id}: missing Rust/Python command parity fixture {fixture_path}"
    fixture = json.loads(
        fixture_path.read_text(encoding="utf-8"),
        object_pairs_hook=strict_object,
        parse_constant=reject_constant,
    )
    validate_command(fixture, f"{case_id} fixture")
    assert normalized_json(normalized_command(fixture)) == normalized_json(
        normalized_command(command)
    ), (
        f"{case_id}: Rust command differs from committed Rust/Python parity fixture; "
        "effective v1 commands differ after applying protocol defaults"
    )


def normalized_command(command):
    """Normalize omitted defaults so explicit and omitted defaults have equal effect."""
    return {
        "schema": command["schema"],
        "objects": [normalized_object(obj) for obj in command["objects"]],
    }


def check_fixture_comparison_policy():
    """Prove defaults compare equally while meaningful scene edits stay visible."""
    recipe = {
        "schema": "blr-scene-commands-v1",
        "objects": [
            {
                "kind": "uv_sphere",
                "name": "sample",
                "location": [0, 0, 0],
                "rotation": [0, 0, 0],
                "scale": [1, 1, 1],
                "color": [1, 1, 1, 1],
                "segments": 16,
                "radius": 1,
            }
        ],
    }
    explicit_defaults = copy.deepcopy(recipe)
    explicit_defaults["objects"][0]["ring_count"] = 8
    validate_command(recipe, "omitted-default parity probe")
    validate_command(explicit_defaults, "explicit-default parity probe")
    assert normalized_json(normalized_command(recipe)) == normalized_json(
        normalized_command(explicit_defaults)
    ), "omitted and explicit protocol defaults must compare equally"

    changes = []
    changed_count = copy.deepcopy(explicit_defaults)
    changed_count["objects"][0]["ring_count"] = 9
    changes.append(("count", changed_count))
    changed_color = copy.deepcopy(explicit_defaults)
    changed_color["objects"][0]["color"] = [0.9, 1, 1, 1]
    changes.append(("color", changed_color))
    changed_name = copy.deepcopy(explicit_defaults)
    changed_name["objects"][0]["name"] = "changed"
    changes.append(("name", changed_name))
    changed_primitive = copy.deepcopy(explicit_defaults)
    changed_primitive["objects"][0].update(kind="cube", size=1)
    for field in ("segments", "ring_count", "radius"):
        changed_primitive["objects"][0].pop(field)
    changes.append(("primitive", changed_primitive))
    for label, changed in changes:
        validate_command(changed, f"changed {label} parity probe")
        assert normalized_json(normalized_command(recipe)) != normalized_json(
            normalized_command(changed)
        ), f"effective {label} changes must remain visible to parity checks"
    print(
        "PASS parity policy: defaults normalize; count/color/name/primitive changes remain visible"
    )


def run_fixture_checks(temp_root: Path):
    fixture_path = ROOT.parent / "protocol" / "fixtures.json"
    fixtures = json.loads(fixture_path.read_text(encoding="utf-8"))
    assert fixtures["schema"] == "blr-scene-protocol-fixtures-v1"
    cases = fixtures["cases"]
    assert isinstance(cases, list)
    case_ids = [item["id"] for item in cases]
    assert all(re.fullmatch(r"[a-z0-9][a-z0-9-]*", case_id) for case_id in case_ids)
    assert len(set(case_ids)) == len(case_ids), "duplicate protocol fixture id"
    body = ["mod blr_demo;", "use blr_demo::{Object, Scene};", "fn main() {"]
    helper_cases = []
    for item in cases:
        case_id = item["id"]
        helper = item.get("helper")
        assert isinstance(helper, dict), f"{case_id}: missing helper metadata"
        assert isinstance(
            helper.get("constructible"), bool
        ), f"{case_id}: helper.constructible must be boolean"
        if not helper["constructible"]:
            continue
        helper_cases.append(item)
        assert isinstance(helper.get("expression"), str) and helper[
            "expression"
        ].startswith("Object::")
        assert isinstance(
            item.get("bridgeAccept"), bool
        ), f"{case_id}: bridgeAccept must be boolean"
        assert isinstance(
            helper.get("addAccept"), bool
        ), f"{case_id}: helper.addAccept must be boolean"
        assert (
            helper["addAccept"] == item["bridgeAccept"]
        ), f"{case_id}: helper and bridge acceptance metadata differ"
        expected_accept = str(helper["addAccept"]).lower()
        body.extend(
            [
                "    {",
                "        let mut scene = Scene::new();",
                f"        let accepted = scene.add({helper['expression']}).is_ok();",
                f'        assert_eq!(accepted, {expected_accept}, "{case_id}: helper acceptance");',
                f'        println!("BLR_HELPER_FIXTURE::{case_id}::accepted={{}}", accepted);',
                "        if accepted {",
                f'            println!("BLR_HELPER_FIXTURE::{case_id}::json={{}}", scene.to_json().expect("fixture scene encodes"));',
                "        }",
                "    }",
            ]
        )
    body.append("}")
    work = temp_root / "protocol-fixtures"
    work.mkdir()
    source = work / "main.rs"
    source.write_text("\n".join(body) + "\n", encoding="utf-8")
    result = run_rustc(source, work, "protocol_fixtures")
    records = {}
    for line in result.stdout.splitlines():
        if line.startswith("BLR_HELPER_FIXTURE::"):
            prefix, value = line.split("=", 1)
            records[prefix] = value
    for item in helper_cases:
        case_id = item["id"]
        accepted_key = f"BLR_HELPER_FIXTURE::{case_id}::accepted"
        assert (
            records.get(accepted_key) == str(item["helper"]["addAccept"]).lower()
        ), f"{case_id}: helper acceptance output"
        if item["helper"]["addAccept"]:
            json_key = f"BLR_HELPER_FIXTURE::{case_id}::json"
            assert json_key in records, f"{case_id}: missing helper serialization"
            fixture_command = json.loads(
                item["commandText"],
                object_pairs_hook=strict_object,
                parse_constant=reject_constant,
            )
            helper_command = json.loads(
                records[json_key],
                object_pairs_hook=strict_object,
                parse_constant=reject_constant,
            )
            assert set(fixture_command) == {"schema", "objects"}
            assert fixture_command["schema"] == "blr-scene-commands-v1"
            assert set(helper_command) == {"schema", "objects"}
            assert helper_command["schema"] == "blr-scene-commands-v1"
            assert (
                len(fixture_command["objects"]) == 1
            ), f"{case_id}: helper fixture must describe one object"
            assert (
                len(helper_command["objects"]) == 1
            ), f"{case_id}: expected one serialized object"
            assert normalized_object(helper_command["objects"][0]) == normalized_object(
                fixture_command["objects"][0]
            ), f"{case_id}: helper serialization differs from protocol fixture"
    assert len(records) == sum(
        1 + int(item["helper"]["addAccept"]) for item in helper_cases
    ), "unexpected helper fixture output"
    print(f"PASS protocol fixtures: {len(helper_cases)} helper cases crosschecked")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--write-command-fixtures",
        type=Path,
        metavar="DIR",
        help="write canonical command JSON generated by the current Rust examples into DIR",
    )
    args = parser.parse_args()
    if not RUSTC:
        raise AssertionError("RUSTC must name a Rust compiler")
    compiler = subprocess.run(
        [*RUSTC, "--version"],
        text=True,
        encoding="utf-8",
        capture_output=True,
        check=False,
    )
    assert compiler.returncode == 0, f"cannot run RUSTC={RUSTC!r}:\n{compiler.stderr}"
    print(f"Using {compiler.stdout.strip()}")
    manifest = json.loads((ROOT / "examples.json").read_text(encoding="utf-8"))
    assert manifest["schema"] == "blr-rust-demo-examples-v2"
    assert manifest["compilerTarget"] == "wasm32-wasip1"
    assert manifest["languages"] == ["rust", "python"]
    assert manifest["helperModule"] == "blr_demo.rs"
    assert (
        manifest["helperSha256"]
        == hashlib.sha256((ROOT / "blr_demo.rs").read_bytes()).hexdigest()
    )
    authoring_library = manifest["authoringLibrary"]
    assert authoring_library["file"] == "libblr.rlib"
    assert authoring_library["compilerVersion"] == "rustc 1.83.0-dev"
    assert authoring_library["target"] == "wasm32-wasip1"
    assert (
        authoring_library["rustcAssetSha256"]
        == "10f06919521c61f177b432ae7fd08cc3d4547efc3b13c2f547560fb53cf05ca6"
    )
    assert (
        authoring_library["sysrootAssetSha256"]
        == "bf29ba33cbf6267c10a1c1838edfff76d19750287159adfa08ab308db922bfdb"
    )
    library_path = ROOT / authoring_library["file"]
    assert library_path.is_file(), f"missing pinned authoring library: {library_path}"
    library_bytes = library_path.read_bytes()
    assert len(library_bytes) == authoring_library["bytes"]
    assert hashlib.sha256(library_bytes).hexdigest() == authoring_library["sha256"]
    assert len(manifest["examples"]) == 4
    assert len({item["id"] for item in manifest["examples"]}) == len(
        manifest["examples"]
    )
    example_names = {path.stem for path in (ROOT / "examples").glob("*.rs")}
    assert example_names == {item["id"] for item in manifest["examples"]}

    check_fixture_comparison_policy()
    with tempfile.TemporaryDirectory(prefix="blr-rust-demo-check-") as temp:
        temp_root = Path(temp)
        for item in manifest["examples"]:
            source_path = ROOT / "examples" / f"{item['id']}.rs"
            assert item["source"] == source_path.read_text(
                encoding="utf-8"
            ), f"{item['id']}: stale manifest source"
            python_path = ROOT / "examples" / f"{item['id']}.py"
            assert item["pythonSource"] == python_path.read_text(
                encoding="utf-8"
            ), f"{item['id']}: stale Python manifest source"
            assert item["rustEntryPoint"] == "scene"
            assert "mod blr_demo;" not in item["source"]
            assert (
                "pub fn scene() -> Result<SceneRecipe, RecipeError>" in item["source"]
            )
            assert "blr::domain::" in item["source"]
            work = temp_root / item["id"]
            work.mkdir()
            result = run_native_example(source_path, work, item["id"])
            command = parse_record(result.stdout, item["id"])
            check_command_fixture(item["id"], command, args.write_command_fixtures)
            fixture_status = (
                "command fixture generated"
                if args.write_command_fixtures is not None
                else "command fixture matched"
            )
            print(
                f"PASS {item['id']}: {len(command['objects'])} objects, {len(result.stdout)} output bytes, {fixture_status}"
            )

        adapter_test_dir = temp_root / "adapter-tests"
        adapter_test_dir.mkdir()
        run_adapter_tests(adapter_test_dir)

        diagnostic_dir = temp_root / "diagnostic"
        diagnostic_dir.mkdir()
        check_source_diagnostic(diagnostic_dir)

        validation_dir = temp_root / "validation"
        validation_dir.mkdir()
        validation = run_rustc(
            ROOT / "tests" / "validation.rs", validation_dir, "validation"
        )
        command = parse_record(validation.stdout, "validation")
        escaped = command["objects"][0]["name"]
        assert escaped == 'quoted "name" \\ path\nline\t\x01'
        print(
            "PASS validation: escaping, invalid values, duplicate names, object and geometry bounds"
        )
        run_fixture_checks(temp_root)


if __name__ == "__main__":
    main()
