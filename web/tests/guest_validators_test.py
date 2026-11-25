#!/usr/bin/env python3
"""Synthetic checks for the guest example and native parity evidence validators.

Dependency-free: no Rust compiler, Blender runtime or network. Each case feeds one malformed
value to the validator that a real command record or parity evidence file would reach.
"""

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GUEST_TESTS = ROOT / "guest" / "tests"


def load(name):
    spec = importlib.util.spec_from_file_location(
        f"blr_{name}_under_test", GUEST_TESTS / f"{name}.py"
    )
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


check_examples = load("check_examples")
recipe_parity = load("run_native_recipe_parity")

NON_FINITE = (float("nan"), float("inf"), float("-inf"))


def valid_command():
    return {
        "schema": "blr-scene-commands-v1",
        "objects": [
            {
                "kind": "cube",
                "name": "cube",
                "location": [0.0, 1.0, 2.0],
                "rotation": [0.0, 0.0, 0.5],
                "scale": [1.0, 1.0, 1.0],
                "color": [0.25, 0.5, 0.75, 1.0],
                "size": 2.0,
            }
        ],
    }


class CommandValidation(unittest.TestCase):
    def assert_rejected(self, command, label):
        with self.subTest(label), self.assertRaises(AssertionError):
            check_examples.validate_command(command, label)

    def test_valid_command_is_accepted(self):
        command = valid_command()
        self.assertIs(check_examples.validate_command(command, "valid"), command)

    def test_bool_is_not_a_transform_or_color_number(self):
        for field, index in (
            ("location", 0),
            ("rotation", 1),
            ("scale", 2),
            ("color", 3),
        ):
            for value in (True, False):
                command = valid_command()
                command["objects"][0][field][index] = value
                self.assert_rejected(command, f"{field}[{index}]={value!r}")

    def test_bool_is_not_a_primitive_dimension(self):
        for kind, field in (
            ("cube", "size"),
            ("plane", "size"),
            ("uv_sphere", "radius"),
            ("cylinder", "depth"),
            ("cone", "radius1"),
            ("cone", "radius2"),
            ("torus", "major_radius"),
        ):
            command = valid_command()
            obj = command["objects"][0]
            obj.pop("size")
            obj["kind"] = kind
            obj[field] = True
            self.assert_rejected(command, f"{kind}.{field}=True")

    def test_segment_counts_must_be_integers_in_range(self):
        for kind, field, low, high in (
            ("uv_sphere", "segments", 3, 64),
            ("uv_sphere", "ring_count", 3, 64),
            ("cylinder", "segments", 3, 128),
            ("cone", "segments", 3, 128),
            ("torus", "major_segments", 3, 64),
            ("torus", "minor_segments", 3, 64),
        ):
            for value in (3.5, float(low), True, low - 1, high + 1, None, "8"):
                command = valid_command()
                obj = command["objects"][0]
                obj.pop("size")
                obj["kind"] = kind
                obj[field] = value
                self.assert_rejected(command, f"{kind}.{field}={value!r}")
            for value in (low, high):
                command = valid_command()
                obj = command["objects"][0]
                obj.pop("size")
                obj["kind"] = kind
                obj[field] = value
                with self.subTest(f"{kind}.{field}={value!r} accepted"):
                    self.assertIs(
                        check_examples.validate_command(command, "valid"), command
                    )

    def test_non_finite_transform_and_color_values_stay_rejected(self):
        for field in ("location", "rotation", "scale", "color"):
            for value in NON_FINITE:
                command = valid_command()
                command["objects"][0][field][0] = value
                self.assert_rejected(command, f"{field}[0]={value!r}")


def capture(name):
    return {
        "name": name,
        "color": [0.25, 0.5, 0.75, 1.0],
        "location": [0.0, 1.0, 2.0],
        "rotation": [0.0, 0.0, 0.5],
        "scale": [1.0, 1.0, 1.0],
        "positions": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        "triangles": [[0, 1, 2]],
    }


def valid_evidence():
    return {
        "schema": "blr-native-recipe-parity-v1",
        "example_id": "fixture",
        "blender_version": [5, 3, 0],
        "native": {"objects": [capture("one")]},
        "python": {"objects": [capture("one")]},
        "parity": {
            "max_position_delta": 0.0,
            "max_transform_delta": 5.0e-7,
            "max_color_delta": 0,
            "vertices": 3,
            "triangles": 1,
        },
    }


class ParityEvidenceValidation(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="blr-parity-validator-")
        self.path = Path(self.directory.name) / "fixture.json"

    def tearDown(self):
        self.directory.cleanup()

    def validate(self, evidence):
        # `json.dumps` writes NaN/Infinity tokens that `json.loads` accepts by default, exactly
        # like a tampered or non-serde evidence file would present them.
        self.path.write_text(json.dumps(evidence), encoding="utf-8")
        return recipe_parity.validate_evidence(self.path, "fixture", 1)

    def assert_rejected(self, evidence, label):
        with self.subTest(label), self.assertRaises(RuntimeError):
            self.validate(evidence)

    def test_valid_evidence_is_accepted(self):
        row = self.validate(valid_evidence())
        self.assertEqual(row["vertices"], 3)
        self.assertEqual(row["triangles"], 1)
        self.assertEqual(row["max_transform_delta"], 5.0e-7)

    def test_non_finite_bool_negative_and_missing_deltas_are_rejected(self):
        for metric in (
            "max_position_delta",
            "max_transform_delta",
            "max_color_delta",
        ):
            for value in (*NON_FINITE, True, False, -1.0e-9, "0", None):
                evidence = valid_evidence()
                evidence["parity"][metric] = value
                self.assert_rejected(evidence, f"{metric}={value!r}")
            evidence = valid_evidence()
            del evidence["parity"][metric]
            self.assert_rejected(evidence, f"missing {metric}")

    def test_geometry_counts_must_be_positive_integers(self):
        for metric in ("vertices", "triangles"):
            for value in (0, -1, 1.5, float("nan"), float("inf"), True, "3", None):
                evidence = valid_evidence()
                evidence["parity"][metric] = value
                self.assert_rejected(evidence, f"{metric}={value!r}")

    def test_non_finite_captured_values_are_rejected(self):
        # serde_json encodes a non-finite f64/f32 as `null`; Python encoders emit NaN tokens.
        for side in ("native", "python"):
            for field, path in (
                ("color", (2,)),
                ("location", (0,)),
                ("rotation", (1,)),
                ("scale", (2,)),
                ("positions", (1, 0)),
            ):
                for value in (*NON_FINITE, None, True):
                    evidence = valid_evidence()
                    target = evidence[side]["objects"][0][field]
                    for index in path[:-1]:
                        target = target[index]
                    target[path[-1]] = value
                    self.assert_rejected(
                        evidence, f"{side}.{field}{list(path)}={value!r}"
                    )

    def test_triangle_indices_must_be_in_range_integers(self):
        for value in (-1, 1.0, True, None, float("nan"), 3, 4):
            evidence = valid_evidence()
            evidence["native"]["objects"][0]["triangles"][0][1] = value
            self.assert_rejected(evidence, f"triangle index {value!r}")


if __name__ == "__main__":
    unittest.main()
