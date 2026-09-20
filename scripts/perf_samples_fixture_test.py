#!/usr/bin/env python3
"""Synthetic sample validation tests; never execute a performance probe."""

import contextlib
import copy
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import perf_samples
from perf_samples import (
    PERF01_WORKLOADS,
    UnavailableEvidence,
    expected_groups,
    main,
    summarize,
)

REVISION = "a" * 40
NORMAL_CELL = "perf03/bmesh/snapshot-verts/grid=256"
RETENTION_CELL = "perf03/bmesh/retention-faces/grid=256,K=8"
PERF01_CELL = "perf01/positions/production/vertices=1024"
PERF02_CELL = "perf02/polygon-indices/production/polygons=1024,corners=32"
PERF05_COLD_CELL = "perf05/operator/operator-resolve-cold/operator=object.select_all"
PERF05_WARM_CELL = (
    "perf05/fake-operator/fake-operator-full-executor-warm/operator=object.select_all"
)


def perf01_fixture_samples():
    samples = []
    for workload, specification in PERF01_WORKLOADS.items():
        for variant in specification["variants"]:
            operation_variant = perf_samples.perf01_operation_variant(workload, variant)
            for dimensions in specification["dimensions"]:
                checksum = perf_samples._perf01_output_length(workload, dimensions)
                for repetition in reversed(range(11)):
                    samples.append(
                        {
                            "row": "BLR-PERF-01",
                            "variant": operation_variant,
                            "cell": dimensions,
                            "repetition": repetition,
                            "setup_ns": 27,
                            "op_ns": repetition,
                            "checksum": checksum,
                            "vm_rss_kb": 100,
                            "vm_hwm_kb": 120,
                            "revision": REVISION,
                            "dirty": "0",
                        }
                    )
                samples.append(
                    {
                        "row": "BLR-PERF-01-observation",
                        "workload": workload,
                        "variant": variant,
                        "cell": dimensions,
                        "result_capacity_scope": specification["capacity_scope"],
                        "result_capacity_bytes": checksum * 4,
                        "retained_result_count": 1,
                        "rss_before_kb": 100,
                        "rss_held_kb": 110,
                        "rss_after_release_kb": 105,
                        "rss_after_cleanup_kb": 102,
                        "datablocks_before": 4,
                        "datablocks_after": 4,
                        "revision": REVISION,
                        "dirty": "0",
                    }
                )
    return samples


def fixture_samples(row):
    if row == "perf01":
        return perf01_fixture_samples()
    samples = []
    for (variant, cell), count in expected_groups(row).items():
        if row == "perf02":
            checksum = int(cell.split(",", 1)[0].removeprefix("polygons="))
        elif row == "perf05":
            checksum = 1
        elif row == "perf06":
            dimension = int(cell.split("=")[1])
            if variant == "map-len-after-drop":
                checksum = dimension + 1
            elif variant.startswith("invalidate-") or variant == "mutex-contention":
                checksum = dimension
            else:
                checksum = 0
        elif row == "perf07":
            requested = int(cell.split("/")[0].split("x")[1])
            checksum = (
                {
                    16: 0x412C099A05BA7A71,
                    64: 0xE8BC1C8F0377C0BD,
                    256: 0xD7589EDD8775FCD1,
                    1024: 0xF58AC974C6A3F27D,
                    4096: 0x61A1F34D91A2B721,
                }[requested]
                if cell.endswith("/all-missing")
                else 0xCBF29CE484222325
            )
        else:
            checksum = 7
        for repetition in reversed(range(count)):
            samples.append(
                {
                    "row": f"BLR-PERF-{row[-2:]}",
                    "variant": variant,
                    "cell": cell,
                    "repetition": repetition,
                    "setup_ns": 27,
                    "op_ns": repetition,
                    "checksum": checksum,
                    "vm_rss_kb": 100,
                    "vm_hwm_kb": 120,
                    "revision": REVISION,
                    "dirty": "0",
                }
            )
            if row == "perf03":
                grid = int(cell.split(",")[0].removeprefix("grid="))
                counts = {
                    64: {"verts": 4096, "edges": 8064, "faces": 3969},
                    256: {"verts": 65536, "edges": 130560, "faces": 65025},
                    512: {"verts": 262144, "edges": 523264, "faces": 261121},
                }
                samples[-1]["checksum"] = counts[grid][variant.split("-")[-1]]
                if variant.startswith("retention-"):
                    samples[-1]["checksum"] *= int(cell.split("K=")[1])
                    samples[-1].update(rss_before_kb=80, rss_after_kb=90)
    return samples


def validate(samples, row="perf07", cell=None):
    return summarize(
        (json.dumps(sample) for sample in samples), row, REVISION, "0", cell
    )


def cell_samples(cell):
    if cell.startswith("perf01/"):
        _, workload, variant, dimensions = cell.split("/")
        return [
            sample
            for sample in fixture_samples("perf01")
            if (
                sample["row"] == "BLR-PERF-01"
                and sample["variant"]
                == perf_samples.perf01_operation_variant(workload, variant)
                and sample["cell"] == dimensions
            )
            or (
                sample["row"] == "BLR-PERF-01-observation"
                and sample["workload"] == workload
                and sample["variant"] == variant
                and sample["cell"] == dimensions
            )
        ]
    row, _, variant, dimensions = cell.split("/")
    return [
        sample
        for sample in fixture_samples(row)
        if (sample["variant"], sample["cell"]) == (variant, dimensions)
    ]


def run_cli(samples, row="perf03", cell=None):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "samples.jsonl"
        path.write_text(
            "\n".join(json.dumps(sample) for sample in samples) + "\n",
            encoding="utf-8",
        )
        argv = [
            "perf_samples.py",
            "--row",
            row,
            "--revision",
            REVISION,
            "--dirty",
            "0",
        ]
        if cell is not None:
            argv.extend(["--cell", cell])
        argv.append(str(path))
        stdout = io.StringIO()
        stderr = io.StringIO()
        with mock.patch.object(sys, "argv", argv), contextlib.redirect_stdout(
            stdout
        ), contextlib.redirect_stderr(stderr):
            status = main()
        return status, stdout.getvalue(), stderr.getvalue()


class SampleValidation(unittest.TestCase):
    def test_perf01_exact_native_matrix_and_per_cell_sample_shape(self):
        cells = perf_samples.native_cells("perf01")
        self.assertEqual(len(cells), 48)
        self.assertEqual(len(set(cells)), 48)
        self.assertIn(PERF01_CELL, cells)
        operations = expected_groups("perf01")
        self.assertEqual(len(operations), 48)
        self.assertIn(("positions-production", "vertices=1024"), operations)
        self.assertIn(("image-read-prior-list-argument", "size=2048"), operations)
        selected = validate(cell_samples(PERF01_CELL), "perf01", PERF01_CELL)
        self.assertEqual(selected["sample_count"], 12)
        self.assertEqual(len(selected["groups"]), 2)
        self.assertEqual(
            [group["kind"] for group in selected["groups"]],
            ["operation", "observation"],
        )
        self.assertEqual(selected["groups"][0]["variant"], "positions-production")
        self.assertEqual(selected["groups"][1]["retained_result_count"], 1)
        self.assertEqual(selected["groups"][1]["result_capacity_bytes"], 1024 * 3 * 4)
        status, stdout, stderr = run_cli(
            cell_samples(PERF01_CELL), row="perf01", cell=PERF01_CELL
        )
        self.assertEqual(status, 0, stderr)
        self.assertEqual(json.loads(stdout)["sample_count"], 12)

    def test_perf01_full_aggregate_requires_every_operation_and_observation(self):
        summary = validate(fixture_samples("perf01"), "perf01")
        self.assertEqual(summary["sample_count"], 576)
        self.assertEqual(len(summary["groups"]), 96)
        self.assertEqual(
            sum(group["kind"] == "operation" for group in summary["groups"]), 48
        )
        self.assertEqual(
            sum(group["kind"] == "observation" for group in summary["groups"]), 48
        )

        missing_observation = fixture_samples("perf01")[:-1]
        with self.assertRaisesRegex(ValueError, "incomplete PERF-01 observation"):
            validate(missing_observation, "perf01")

    def test_perf02_exact_polygon_matrix_and_checksum(self):
        cells = perf_samples.native_cells("perf02")
        self.assertEqual(len(cells), 15)
        self.assertEqual(len(set(cells)), 15)
        self.assertIn(PERF02_CELL, cells)
        groups = expected_groups("perf02")
        self.assertEqual(len(groups), 15)
        self.assertTrue(all(count == 11 for count in groups.values()))
        selected = validate(cell_samples(PERF02_CELL), "perf02", PERF02_CELL)
        self.assertEqual(selected["sample_count"], 11)
        self.assertEqual(selected["groups"][0]["checksum"], 1024)
        self.assertEqual(selected["groups"][0]["kind"], "operation")

        original = fixture_samples("perf02")
        bad = copy.deepcopy(original)
        bad[0]["checksum"] += 1
        with self.assertRaisesRegex(ValueError, "PERF-02 polygon count"):
            validate(bad, "perf02")
        bad = copy.deepcopy(original)
        bad[0]["row"] = "BLR-PERF-05"
        with self.assertRaisesRegex(ValueError, "source identity"):
            validate(bad, "perf02")

    def test_perf05_exact_cold_warm_matrix_and_checksums(self):
        cells = perf_samples.native_cells("perf05")
        self.assertEqual(len(cells), 20)
        self.assertEqual(len(set(cells)), 20)
        self.assertIn(PERF05_COLD_CELL, cells)
        self.assertIn(PERF05_WARM_CELL, cells)
        groups = expected_groups("perf05")
        self.assertEqual(len(groups), 20)
        self.assertEqual(sum(count == 1 for count in groups.values()), 10)
        self.assertEqual(sum(count == 11 for count in groups.values()), 10)

        cold = validate(cell_samples(PERF05_COLD_CELL), "perf05", PERF05_COLD_CELL)
        warm = validate(cell_samples(PERF05_WARM_CELL), "perf05", PERF05_WARM_CELL)
        self.assertEqual(cold["sample_count"], 1)
        self.assertEqual(warm["sample_count"], 11)
        self.assertEqual(cold["groups"][0]["checksum"], 1)
        self.assertEqual(warm["groups"][0]["checksum"], 1)

        original = fixture_samples("perf05")
        cold_samples = cell_samples(PERF05_COLD_CELL)
        overcount = cold_samples + [copy.deepcopy(cold_samples[0])]
        with self.assertRaisesRegex(ValueError, "duplicate repetition"):
            validate(overcount, "perf05", PERF05_COLD_CELL)
        warm_samples = cell_samples(PERF05_WARM_CELL)
        missing = warm_samples[:-1]
        with self.assertRaisesRegex(ValueError, "incomplete matrix"):
            validate(missing, "perf05", PERF05_WARM_CELL)
        bad = copy.deepcopy(original)
        bad[0]["variant"] = "operator-resolve-unknown"
        with self.assertRaisesRegex(ValueError, "unexpected matrix group"):
            validate(bad, "perf05")
        bad = copy.deepcopy(original)
        bad[0]["row"] = "BLR-PERF-02"
        with self.assertRaisesRegex(ValueError, "source identity"):
            validate(bad, "perf05")

    def test_perf01_observation_capacity_retention_and_cleanup_contract(self):
        original = fixture_samples("perf01")
        observation_index = next(
            index
            for index, sample in enumerate(original)
            if sample["row"] == "BLR-PERF-01-observation"
        )
        for field, value in [
            ("result_capacity_bytes", 1),
            ("retained_result_count", 2),
            ("datablocks_after", 5),
            ("result_capacity_scope", "wrong-scope"),
        ]:
            bad = copy.deepcopy(original)
            bad[observation_index][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate(bad, "perf01")

    def test_perf01_missing_any_observation_memory_is_unavailable(self):
        original = fixture_samples("perf01")
        observation_index = next(
            index
            for index, sample in enumerate(original)
            if sample["row"] == "BLR-PERF-01-observation"
        )
        for field in [
            "rss_before_kb",
            "rss_held_kb",
            "rss_after_release_kb",
            "rss_after_cleanup_kb",
        ]:
            bad = copy.deepcopy(original)
            bad[observation_index][field] = None
            with self.subTest(field=field), self.assertRaises(UnavailableEvidence):
                validate(bad, "perf01")

    def test_perf01_sample_identity_and_workload_prefix_are_strict(self):
        original = fixture_samples("perf01")
        operation_index = next(
            index
            for index, sample in enumerate(original)
            if sample["row"] == "BLR-PERF-01"
        )
        for field, value in [
            ("variant", "production"),
            ("row", "BLR-PERF-01-observation"),
            ("checksum", 1024),
        ]:
            bad = copy.deepcopy(original)
            bad[operation_index][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate(bad, "perf01")

    def test_missing_memory_is_unavailable_not_zero_or_accepted(self):
        for row in ["perf02", "perf03", "perf04", "perf05", "perf06", "perf07"]:
            for field in ["vm_rss_kb", "vm_hwm_kb"]:
                samples = fixture_samples(row)
                samples[0][field] = None
                with self.subTest(row=row, field=field), self.assertRaises(
                    UnavailableEvidence
                ):
                    validate(samples, row)
        for field in ["rss_before_kb", "rss_after_kb"]:
            samples = fixture_samples("perf03")
            retained = next(
                sample
                for sample in samples
                if sample["variant"].startswith("retention-")
            )
            retained[field] = None
            with self.subTest(field=field), self.assertRaises(UnavailableEvidence):
                validate(samples, "perf03")

    def test_empty_map_miss_cannot_be_reported_as_held_hit(self):
        samples = fixture_samples("perf06")
        for sample in samples:
            if sample["variant"] == "map-empty-miss":
                sample["variant"] = "map-hit"
        with self.assertRaisesRegex(ValueError, "unexpected matrix group"):
            validate(samples, "perf06")

    def test_exact_distributions_and_matrix_sizes(self):
        for row, total, groups in [
            ("perf02", 165, 15),
            ("perf03", 234, 54),
            ("perf04", 1991, 181),
            ("perf05", 120, 20),
            ("perf06", 292, 32),
            ("perf07", 330, 30),
        ]:
            summary = validate(fixture_samples(row), row)
            self.assertEqual(summary["sample_count"], total)
            self.assertEqual(len(summary["groups"]), groups)
            for group in summary["groups"]:
                expected = (
                    {"min": 0, "median": 5, "p95": 10, "max": 10}
                    if group["samples"] == 11
                    else {"min": 0, "median": 0, "p95": 0, "max": 0}
                )
                self.assertEqual(group["op_ns"], expected)

    def test_bmesh_retention_memory_and_kind_counts(self):
        original = fixture_samples("perf03")
        summary = validate(original, "perf03")
        observations = [
            group for group in summary["groups"] if group["kind"] == "observation"
        ]
        self.assertEqual(len(observations), 36)
        for group in observations:
            self.assertEqual(group["retention_rss_kb"], {"before": 80, "after": 90})
        index = next(
            index
            for index, sample in enumerate(original)
            if sample["variant"] == "retention-verts"
        )
        for key, value in [
            ("rss_before_kb", None),
            ("rss_after_kb", -1),
            ("op_ns", 1),
            ("checksum", 1),
        ]:
            bad = copy.deepcopy(original)
            bad[index][key] = value
            with self.subTest(field=key), self.assertRaises(ValueError):
                validate(bad, "perf03")
        missing = copy.deepcopy(original)
        del missing[index]["rss_after_kb"]
        with self.assertRaises(ValueError):
            validate(missing, "perf03")
        wrong_kind_count = copy.deepcopy(original)
        wrong_kind_count[0]["checksum"] = 8064
        with self.assertRaisesRegex(ValueError, "element count"):
            validate(wrong_kind_count, "perf03")

    def test_bmesh_matrix_rejects_missing_retention_and_subsets(self):
        original = fixture_samples("perf03")
        for variant in ["retention-faces", "subset-edges"]:
            bad = [sample for sample in original if sample["variant"] != variant]
            with self.subTest(variant=variant), self.assertRaisesRegex(
                ValueError, "incomplete matrix"
            ):
                validate(bad, "perf03")

    def test_perf04_exact_scenarios_and_cell_isolation(self):
        groups = expected_groups("perf04")
        self.assertEqual(len({dimensions for _, dimensions in groups}), 27)
        self.assertIn(
            ("member-receiver-unselected-active-receiver", "objects=1,selected=0"),
            groups,
        )
        self.assertIn(
            ("member-receiver-selected-active-other", "objects=4,selected=1"), groups
        )
        self.assertNotIn(
            ("member-receiver-selected-active-none", "objects=4,selected=0"), groups
        )
        self.assertNotIn(
            ("member-receiver-unselected-active-other", "objects=1,selected=0"), groups
        )
        self.assertNotIn(
            ("member-receiver-unselected-active-none", "objects=4,selected=4"), groups
        )
        samples = fixture_samples("perf04")
        first = samples[:11]
        cell = f"perf04/selection/{first[0]['variant']}/{first[0]['cell']}"
        summary = validate(first, "perf04", cell)
        self.assertEqual(summary["sample_count"], 11)
        for bad in [first[:-1], first + [first[0]], samples]:
            with self.assertRaises(ValueError):
                validate(bad, "perf04", cell)
        wrong = copy.deepcopy(first)
        wrong[0]["checksum"] += 1
        with self.assertRaisesRegex(ValueError, "checksum changed"):
            validate(wrong, "perf04", cell)
        for bad_cell in [
            cell.replace("selection", "bmesh"),
            cell.replace("perf04", "perf03"),
        ]:
            with self.assertRaises(ValueError):
                validate(first, "perf04", bad_cell)
        status, stdout, stderr = run_cli(first, row="perf04", cell=cell)
        self.assertEqual(status, 0, stderr)
        self.assertEqual(json.loads(stdout)["cell"], cell)

    def test_selected_perf03_normal_cell_has_explicit_scope(self):
        summary = validate(cell_samples(NORMAL_CELL), "perf03", NORMAL_CELL)
        self.assertEqual(summary["cell"], NORMAL_CELL)
        self.assertEqual(
            summary["scope"],
            "raw sample validation; selected native cell; not complete R5 acceptance",
        )
        self.assertEqual(summary["sample_count"], 11)
        self.assertEqual(len(summary["groups"]), 1)
        self.assertEqual(summary["groups"][0]["cell"], "grid=256")

    def test_selected_perf03_retention_cell_preserves_memory_evidence(self):
        summary = validate(cell_samples(RETENTION_CELL), "perf03", RETENTION_CELL)
        self.assertEqual(summary["sample_count"], 1)
        self.assertEqual(summary["groups"][0]["kind"], "observation")
        self.assertEqual(
            summary["groups"][0]["retention_rss_kb"], {"before": 80, "after": 90}
        )

    def test_selected_cell_isolation_rejects_other_cells_and_rows(self):
        samples = cell_samples(NORMAL_CELL)
        other_cell = cell_samples("perf03/bmesh/subset-verts/grid=256")
        with self.assertRaisesRegex(ValueError, "unexpected matrix group"):
            validate(samples + other_cell, "perf03", NORMAL_CELL)

        wrong_row = copy.deepcopy(samples)
        wrong_row[0]["row"] = "BLR-PERF-06"
        with self.assertRaisesRegex(ValueError, "source identity"):
            validate(wrong_row, "perf03", NORMAL_CELL)

    def test_selected_cell_rejects_incomplete_and_duplicate_samples(self):
        samples = cell_samples(NORMAL_CELL)
        with self.assertRaisesRegex(ValueError, "incomplete matrix"):
            validate(samples[:-1], "perf03", NORMAL_CELL)
        with self.assertRaisesRegex(ValueError, "duplicate repetition"):
            validate(samples + [samples[0]], "perf03", NORMAL_CELL)

    def test_selected_cell_rejects_unknown_or_malformed_ids(self):
        samples = cell_samples(NORMAL_CELL)
        for cell in [
            "perf03/bmesh/snapshot-verts/grid=999",
            "perf03/bmesh/snapshot-verts/grid=256/extra",
            "perf03/bmesh/snapshot-verts",
            "perf03/bmesh//grid=256",
            "perf06/bmesh/snapshot-verts/grid=256",
        ]:
            with self.subTest(cell=cell), self.assertRaises(ValueError):
                validate(samples, "perf03", cell)
        with self.assertRaisesRegex(ValueError, "only supported"):
            validate(samples, "perf06", NORMAL_CELL)
        status, stdout, stderr = run_cli(
            samples, cell="perf03/bmesh/snapshot-verts/grid=999"
        )
        self.assertEqual(status, 1)
        self.assertEqual(stdout, "")
        self.assertIn("invalid performance samples", stderr)

    def test_selected_unavailable_memory_exits_three(self):
        samples = cell_samples(RETENTION_CELL)
        samples[0]["rss_after_kb"] = None
        status, stdout, stderr = run_cli(samples, cell=RETENTION_CELL)
        self.assertEqual(status, 3)
        self.assertEqual(stdout, "")
        self.assertIn("unavailable performance evidence", stderr)

    def test_cli_selected_cell_and_full_matrix(self):
        status, stdout, stderr = run_cli(cell_samples(NORMAL_CELL), cell=NORMAL_CELL)
        self.assertEqual(status, 0, stderr)
        self.assertEqual(stderr, "")
        selected = json.loads(stdout)
        self.assertEqual(selected["cell"], NORMAL_CELL)
        self.assertEqual(selected["sample_count"], 11)

        status, stdout, stderr = run_cli(fixture_samples("perf03"))
        self.assertEqual(status, 0, stderr)
        self.assertEqual(stderr, "")
        full = json.loads(stdout)
        self.assertNotIn("cell", full)
        self.assertEqual(full["sample_count"], 234)
        self.assertEqual(len(full["groups"]), 54)

    def test_missing_duplicate_and_extra_samples(self):
        original = fixture_samples("perf07")
        for bad in [original[:-1], original + [original[0]], []]:
            with self.subTest(length=len(bad)), self.assertRaises(ValueError):
                validate(bad)

    def test_malformed_fields(self):
        original = fixture_samples("perf07")
        mutations = [
            ("revision", "b" * 40),
            ("dirty", "1"),
            ("row", "BLR-PERF-06"),
            ("cell", "unknown"),
            ("variant", []),
            ("repetition", 11),
            ("op_ns", -1),
            ("setup_ns", True),
            ("checksum", 1.5),
            ("vm_rss_kb", None),
            ("vm_hwm_kb", 99),
            ("op_ns", 2**128),
        ]
        for key, value in mutations:
            bad = copy.deepcopy(original)
            bad[0][key] = value
            with self.subTest(field=key, value=value), self.assertRaises(ValueError):
                validate(bad)
        for key in ["op_ns", "revision"]:
            bad = copy.deepcopy(original)
            del bad[0][key]
            with self.assertRaises(ValueError):
                validate(bad)

    def test_checksum_mismatch_within_and_between_variants(self):
        samples = fixture_samples("perf07")
        samples[0]["checksum"] = 8
        with self.assertRaisesRegex(ValueError, "checksum"):
            validate(samples)
        for sample in samples:
            if sample["variant"] == "production":
                sample["checksum"] = 8
        with self.assertRaisesRegex(ValueError, "checksum"):
            validate(samples)

    def test_host_semantic_checksums_are_bound_to_fixture(self):
        for row in ["perf06", "perf07"]:
            original = fixture_samples(row)
            for variant, cell in expected_groups(row):
                bad = copy.deepcopy(original)
                for sample in bad:
                    # Mutate every repetition and both PERF07 candidates together: internal
                    # consistency cannot substitute for the independently expected answer.
                    if sample["cell"] == cell and (
                        row == "perf07" or sample["variant"] == variant
                    ):
                        sample["checksum"] += 1
                with self.subTest(row=row, variant=variant, cell=cell):
                    with self.assertRaisesRegex(ValueError, "checksum"):
                        validate(bad, row)

    def test_host_observations_cannot_claim_timing(self):
        samples = fixture_samples("perf06")
        observation = next(
            item for item in samples if item["variant"] == "map-len-after-drop"
        )
        observation["op_ns"] = 1
        with self.assertRaisesRegex(ValueError, "observation"):
            validate(samples, "perf06")

    def test_invalid_json_and_duplicate_keys(self):
        for text in ["", "[]", "{", '{"row": 1, "row": 2}', "NaN"]:
            with self.subTest(text=text), self.assertRaises(ValueError):
                summarize([text], "perf07", REVISION, "0")


if __name__ == "__main__":
    unittest.main()
