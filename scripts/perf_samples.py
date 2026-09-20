#!/usr/bin/env python3
"""Validate native performance samples without measurements.

Exit 1 rejects invalid input; exit 3 marks unavailable memory evidence. Neither emits a summary.
"""

import argparse
import json
import re
import sys
from pathlib import Path


class UnavailableEvidence(ValueError):
    """A required measurement is explicitly unavailable rather than malformed."""


PERF01_MESH_DIMENSIONS = tuple(
    f"vertices={count}" for count in [1024, 16384, 262144, 1048576]
)
PERF01_IMAGE_DIMENSIONS = tuple(f"size={size}" for size in [256, 512, 1024, 2048])
PERF01_WORKLOADS = {
    "positions": {
        "variants": ("production", "prior-list-buffer"),
        "dimensions": PERF01_MESH_DIMENSIONS,
        "components": 3,
        "capacity_scope": "validation-flattened-rust-output",
    },
    "normals": {
        "variants": ("production", "prior-list-buffer"),
        "dimensions": PERF01_MESH_DIMENSIONS,
        "components": 3,
        "capacity_scope": "validation-flattened-rust-output",
    },
    "scalar-attributes": {
        "variants": ("production", "prior-list-buffer"),
        "dimensions": PERF01_MESH_DIMENSIONS,
        "components": 1,
        "capacity_scope": "validation-flattened-rust-output",
    },
    "vector-attributes": {
        "variants": ("production", "prior-list-buffer"),
        "dimensions": PERF01_MESH_DIMENSIONS,
        "components": 3,
        "capacity_scope": "validation-flattened-rust-output",
    },
    "image-read": {
        "variants": ("production", "prior-list-argument"),
        "dimensions": PERF01_IMAGE_DIMENSIONS,
        "components": 4,
        "capacity_scope": "rust-readback-output",
    },
    "image-write": {
        "variants": ("production", "prior-list-argument"),
        "dimensions": PERF01_IMAGE_DIMENSIONS,
        "components": 4,
        "capacity_scope": "rust-readback-output",
    },
}

PERF02_VARIANTS = ("production", "bulk-list-buffer", "bulk-byte-buffer")
PERF02_DIMENSIONS = tuple(
    f"polygons={count},corners=32" for count in [256, 1024, 4096, 8192, 16384]
)
PERF05_DIMENSIONS = ("operator=object.select_all",)
PERF05_WORKLOADS = {
    "operator": tuple(
        f"operator-{stage}-{mode}"
        for stage in ["resolve", "kwargs", "call", "outcome", "full-executor"]
        for mode in ["cold", "warm"]
    ),
    "fake-operator": tuple(
        f"fake-operator-{stage}-{mode}"
        for stage in ["resolve", "kwargs", "call", "outcome", "full-executor"]
        for mode in ["cold", "warm"]
    ),
}


def perf01_operation_variant(workload, variant):
    """Match the emitter's workload-prefixed sample variant."""
    return f"{workload}-{variant}"


def _perf01_cell_info(cell):
    if not isinstance(cell, str):
        raise ValueError(f"malformed PERF-01 native cell ID: {cell!r}")
    parts = cell.split("/")
    if len(parts) != 4 or parts[0] != "perf01":
        raise ValueError(f"malformed PERF-01 native cell ID: {cell!r}")
    workload, variant, dimensions = parts[1:]
    specification = PERF01_WORKLOADS.get(workload)
    if specification is None:
        raise ValueError(f"unknown PERF-01 native workload in cell ID: {cell!r}")
    if variant not in specification["variants"]:
        raise ValueError(f"unknown PERF-01 native variant in cell ID: {cell!r}")
    if dimensions not in specification["dimensions"]:
        raise ValueError(f"unknown PERF-01 native dimensions in cell ID: {cell!r}")
    return workload, variant, dimensions, specification


def _perf01_output_length(workload, dimensions):
    prefix, value = dimensions.split("=", 1)
    count = int(value)
    if prefix == "vertices":
        return count * PERF01_WORKLOADS[workload]["components"]
    if prefix == "size":
        return count * count * PERF01_WORKLOADS[workload]["components"]
    raise ValueError(f"invalid PERF-01 dimensions: {dimensions}")


def _perf01_observation_keys(cell=None):
    if cell is not None:
        workload, variant, dimensions, _ = _perf01_cell_info(cell)
        return {(workload, variant, dimensions): 1}
    return {
        (workload, variant, dimensions): 1
        for workload, specification in PERF01_WORKLOADS.items()
        for variant in specification["variants"]
        for dimensions in specification["dimensions"]
    }


def expected_groups(row):
    """Return operation groups in the declared probe matrix."""
    groups = {}
    if row == "perf01":
        for workload, specification in PERF01_WORKLOADS.items():
            for variant in specification["variants"]:
                operation_variant = perf01_operation_variant(workload, variant)
                for dimensions in specification["dimensions"]:
                    groups[(operation_variant, dimensions)] = 11
    elif row == "perf02":
        for dimensions in PERF02_DIMENSIONS:
            for variant in PERF02_VARIANTS:
                groups[(variant, dimensions)] = 11
    elif row == "perf03":
        for grid in [64, 256, 512]:
            for kind in ["verts", "edges", "faces"]:
                for operation in ["snapshot", "subset"]:
                    groups[(f"{operation}-{kind}", f"grid={grid}")] = 11
                for retained in [0, 1, 4, 8]:
                    groups[(f"retention-{kind}", f"grid={grid},K={retained}")] = 1
    elif row == "perf04":
        for objects in [1, 4, 16, 64, 256, 1024]:
            for selected in [0, 1, 4, 16, 64, 256, 512]:
                if selected > objects:
                    continue
                cell = f"objects={objects},selected={selected}"
                for receiver in ["selected", "unselected"]:
                    if (receiver == "selected" and selected == 0) or (
                        receiver == "unselected" and selected == objects
                    ):
                        continue
                    for active in ["receiver", "other", "none"]:
                        if active == "other" and objects == 1:
                            continue
                        groups[
                            (f"member-receiver-{receiver}-active-{active}", cell)
                        ] = 11
                for active in ["member", "none"]:
                    groups[(f"nonmember-receiver-absent-active-{active}", cell)] = 11
    elif row == "perf05":
        for workload, variants in PERF05_WORKLOADS.items():
            for variant in variants:
                mode = variant.rsplit("-", 1)[1]
                groups[(variant, PERF05_DIMENSIONS[0])] = 11 if mode == "warm" else 1
    elif row == "perf07":
        for available, requested in [
            (64, 64),
            (256, 256),
            (1024, 1024),
            (4096, 4096),
            (16384, 16),
        ]:
            for ordering in ["all-missing", "tail-hit", "front-hit"]:
                for variant in ["production", "prior-nested-scan"]:
                    groups[(variant, f"{available}x{requested}/{ordering}")] = 11
    elif row == "perf06":
        for entries in [0, 1, 32, 256, 2048, 16384]:
            cell = f"entries={entries}"
            for variant in [
                "map-empty-miss" if entries == 0 else "map-hit",
                "map-miss-sweep",
            ]:
                groups[(variant, cell)] = 11
            groups[("map-len-after-drop", cell)] = 1
        for scan in [1, 8, 64, 512, 4096]:
            for position in ["first", "last"]:
                groups[(f"invalidate-{position}", f"scan={scan}")] = 11
        for threads in [1, 2, 4, 8]:
            groups[("mutex-contention", f"threads={threads}")] = 11
    else:
        raise ValueError(f"unsupported row: {row}")
    return groups


def host_expected_checksum(row, variant, cell):
    """Derive Linux/amd64 host-row results independently of supplied samples."""
    if row == "perf06":
        dimension = int(cell.split("=", 1)[1])
        if variant in {"map-empty-miss", "map-hit", "map-miss-sweep"}:
            return 0  # New generation cells start at zero; hits never increment them.
        if variant == "map-len-after-drop":
            return dimension + 1  # Held entries plus the last transient entry.
        if variant in {"invalidate-first", "invalidate-last", "mutex-contention"}:
            return dimension
        raise ValueError(f"unknown PERF-06 checksum variant: {variant}")
    if row == "perf07":
        dimensions, ordering = cell.split("/", 1)
        requested = int(dimensions.split("x", 1)[1])
        # Front/tail-hit fixtures request only available names. All-missing fixtures retain
        # each Absent name in requested order, including its fixed-width decimal suffix.
        names = (
            (f"Absent.{index:06}" for index in range(requested))
            if ordering == "all-missing"
            else ()
        )
        checksum = 0xCBF29CE484222325
        for name in names:
            encoded = name.encode("utf-8")
            for byte in len(encoded).to_bytes(8, "little") + encoded + b"\xff":
                checksum = ((checksum ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
        return checksum
    raise ValueError(f"unsupported host checksum row: {row}")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


NATIVE_WORKLOADS = {
    "perf02": "polygon-indices",
    "perf03": "bmesh",
    "perf04": "selection",
}


def native_cells(row):
    if row == "perf01":
        return {
            f"perf01/{workload}/{variant}/{dimensions}": (
                perf01_operation_variant(workload, variant),
                dimensions,
            )
            for workload, specification in PERF01_WORKLOADS.items()
            for variant in specification["variants"]
            for dimensions in specification["dimensions"]
        }
    if row == "perf05":
        return {
            f"{row}/{workload}/{variant}/{dimensions}": (variant, dimensions)
            for workload, variants in PERF05_WORKLOADS.items()
            for variant in variants
            for dimensions in PERF05_DIMENSIONS
        }
    if row not in NATIVE_WORKLOADS:
        raise ValueError(
            "--cell is only supported for perf01, perf02, perf03, perf04, and perf05"
        )
    workloads = (NATIVE_WORKLOADS[row],)
    return {
        f"{row}/{workload}/{variant}/{dimensions}": (variant, dimensions)
        for workload in workloads
        for variant, dimensions in expected_groups(row)
    }


def selected_groups(row, cell):
    cells = native_cells(row)
    if not isinstance(cell, str) or cell not in cells:
        raise ValueError(f"unknown or malformed {row} native cell ID: {cell!r}")
    key = cells[cell]
    return {key: expected_groups(row)[key]}


PERF01_OPERATION_FIELDS = {
    "row",
    "variant",
    "cell",
    "repetition",
    "setup_ns",
    "op_ns",
    "checksum",
    "vm_rss_kb",
    "vm_hwm_kb",
    "revision",
    "dirty",
}
PERF01_OBSERVATION_FIELDS = {
    "row",
    "workload",
    "variant",
    "cell",
    "result_capacity_scope",
    "result_capacity_bytes",
    "retained_result_count",
    "rss_before_kb",
    "rss_held_kb",
    "rss_after_release_kb",
    "rss_after_cleanup_kb",
    "datablocks_before",
    "datablocks_after",
    "revision",
    "dirty",
}


def _perf01_integer(sample, field, *, memory=False):
    value = sample[field]
    if value is None and memory:
        raise UnavailableEvidence(f"required memory evidence is unavailable: {field}")
    if type(value) is not int or not 0 <= value < 2**128:
        raise ValueError(f"{field} must be a present nonnegative integer below 2^128")
    return value


def _perf01_summary_operation(variant, dimensions, samples):
    values = list(samples.values())
    times = sorted(sample["op_ns"] for sample in values)
    count = len(times)
    return {
        "variant": variant,
        "cell": dimensions,
        "samples": count,
        "checksum": values[0]["checksum"],
        "kind": "operation",
        "op_ns": {
            "min": times[0],
            "median": times[count // 2],
            "p95": times[(95 * count + 99) // 100 - 1],
            "max": times[-1],
        },
        "setup_ns": sorted({sample["setup_ns"] for sample in values}),
        "max_vm_rss_kb": max(sample["vm_rss_kb"] for sample in values),
        "max_vm_hwm_kb": max(sample["vm_hwm_kb"] for sample in values),
    }


def _perf01_summary_observation(workload, variant, dimensions, sample):
    return {
        "workload": workload,
        "variant": variant,
        "cell": dimensions,
        "samples": 1,
        "kind": "observation",
        "result_capacity_scope": sample["result_capacity_scope"],
        "result_capacity_bytes": sample["result_capacity_bytes"],
        "retained_result_count": sample["retained_result_count"],
        "retention_rss_kb": {
            "before": sample["rss_before_kb"],
            "held": sample["rss_held_kb"],
            "after_release": sample["rss_after_release_kb"],
            "after_cleanup": sample["rss_after_cleanup_kb"],
        },
        "datablocks": {
            "before": sample["datablocks_before"],
            "after": sample["datablocks_after"],
        },
    }


def summarize_perf01(lines, revision, dirty, cell=None):
    """Validate one native PERF-01 cell or the complete 48-cell aggregate."""
    if not re.fullmatch(r"[0-9a-f]{40}", revision) or dirty not in ("0", "1"):
        raise ValueError("expected a full lowercase source SHA and dirty=0 or 1")
    expected_operations = (
        expected_groups("perf01") if cell is None else selected_groups("perf01", cell)
    )
    expected_observations = _perf01_observation_keys(cell)
    operation_groups = {key: {} for key in expected_operations}
    observation_groups = {key: None for key in expected_observations}
    for number, line in enumerate(lines, 1):
        try:
            sample = json.loads(line, object_pairs_hook=unique_object)
            if not isinstance(sample, dict):
                raise ValueError("sample must be a JSON object")
            sample_row = sample.get("row")
            if sample_row == "BLR-PERF-01":
                if sample.keys() != PERF01_OPERATION_FIELDS:
                    raise ValueError(
                        "PERF-01 operation has missing or unexpected fields"
                    )
                if (sample["revision"], sample["dirty"]) != (revision, dirty):
                    raise ValueError("sample row/source identity differs from driver")
                for field in [
                    "repetition",
                    "setup_ns",
                    "op_ns",
                    "checksum",
                    "vm_rss_kb",
                    "vm_hwm_kb",
                ]:
                    _perf01_integer(sample, field, memory=field.startswith("vm_"))
                if sample["vm_hwm_kb"] < sample["vm_rss_kb"]:
                    raise ValueError("HWM is less than RSS")
                if not isinstance(sample["variant"], str) or not isinstance(
                    sample["cell"], str
                ):
                    raise ValueError("variant and cell must be strings")
                key = (sample["variant"], sample["cell"])
                if key not in expected_operations:
                    raise ValueError(f"unexpected PERF-01 operation group: {key}")
                workload, candidate = next(
                    (
                        (workload, candidate)
                        for workload, specification in PERF01_WORKLOADS.items()
                        for candidate in specification["variants"]
                        if perf01_operation_variant(workload, candidate)
                        == sample["variant"]
                    ),
                    (None, None),
                )
                if workload is None:
                    raise ValueError(
                        f"unknown PERF-01 operation variant: {sample['variant']}"
                    )
                dimensions = sample["cell"]
                specification = PERF01_WORKLOADS[workload]
                if dimensions not in specification["dimensions"]:
                    raise ValueError(
                        f"unknown PERF-01 operation dimensions: {dimensions}"
                    )
                expected_checksum = _perf01_output_length(workload, dimensions)
                if sample["checksum"] != expected_checksum:
                    raise ValueError(
                        "PERF-01 operation checksum differs from the declared workload"
                    )
                repetition = sample["repetition"]
                if (
                    repetition >= expected_operations[key]
                    or repetition in operation_groups[key]
                ):
                    raise ValueError("out-of-range or duplicate repetition")
                operation_groups[key][repetition] = sample
            elif sample_row == "BLR-PERF-01-observation":
                if sample.keys() != PERF01_OBSERVATION_FIELDS:
                    raise ValueError(
                        "PERF-01 observation has missing or unexpected fields"
                    )
                if (sample["revision"], sample["dirty"]) != (revision, dirty):
                    raise ValueError("sample row/source identity differs from driver")
                if (
                    not isinstance(sample["workload"], str)
                    or not isinstance(sample["variant"], str)
                    or not isinstance(sample["cell"], str)
                ):
                    raise ValueError(
                        "PERF-01 observation identity fields must be strings"
                    )
                specification = PERF01_WORKLOADS.get(sample["workload"])
                if (
                    specification is None
                    or sample["variant"] not in specification["variants"]
                ):
                    raise ValueError("unknown PERF-01 observation workload or variant")
                if sample["cell"] not in specification["dimensions"]:
                    raise ValueError("unknown PERF-01 observation dimensions")
                key = (sample["workload"], sample["variant"], sample["cell"])
                if key not in observation_groups:
                    raise ValueError(f"unexpected PERF-01 observation group: {key}")
                if observation_groups[key] is not None:
                    raise ValueError("duplicate PERF-01 observation")
                for field in [
                    "result_capacity_bytes",
                    "retained_result_count",
                    "datablocks_before",
                    "datablocks_after",
                ]:
                    _perf01_integer(sample, field)
                for field in [
                    "rss_before_kb",
                    "rss_held_kb",
                    "rss_after_release_kb",
                    "rss_after_cleanup_kb",
                ]:
                    _perf01_integer(sample, field, memory=True)
                expected_bytes = (
                    _perf01_output_length(sample["workload"], sample["cell"]) * 4
                )
                if sample["result_capacity_scope"] != specification["capacity_scope"]:
                    raise ValueError(
                        "PERF-01 result capacity scope differs from workload"
                    )
                if sample["retained_result_count"] != 1:
                    raise ValueError(
                        "PERF-01 native cell must retain exactly one result"
                    )
                if (
                    sample["result_capacity_bytes"] < expected_bytes
                    or sample["result_capacity_bytes"] % 4
                ):
                    raise ValueError(
                        "PERF-01 result capacity is below the declared output bytes"
                    )
                if sample["datablocks_before"] != sample["datablocks_after"]:
                    raise ValueError(
                        "PERF-01 datablock cleanup changed the collection count"
                    )
                observation_groups[key] = sample
            else:
                raise ValueError("unexpected PERF-01 sample row")
        except UnavailableEvidence as error:
            raise UnavailableEvidence(f"line {number}: {error}") from error
        except (ValueError, TypeError, KeyError) as error:
            raise ValueError(f"line {number}: {error}") from error

    results = []
    for key, samples in operation_groups.items():
        if len(samples) != expected_operations[key]:
            raise ValueError(
                f"incomplete PERF-01 operation group {key}: {len(samples)} samples"
            )
        checksums = {sample["checksum"] for sample in samples.values()}
        if len(checksums) != 1:
            raise ValueError(f"semantic checksum changed within PERF-01 group {key}")
        results.append(_perf01_summary_operation(*key, samples))
    for (workload, variant, dimensions), sample in observation_groups.items():
        if sample is None:
            raise ValueError(
                f"incomplete PERF-01 observation group {(workload, variant, dimensions)}"
            )
        results.append(
            _perf01_summary_observation(workload, variant, dimensions, sample)
        )
    result = {
        "schema_version": 1,
        "row": "perf01",
        "revision": revision,
        "dirty": dirty,
        "sample_count": sum(expected_operations.values()) + len(expected_observations),
        "percentile_method": "nearest-rank",
        "scope": (
            "raw sample validation; selected native cell; not complete R5 acceptance"
            if cell is not None
            else "raw sample validation; not complete R5 acceptance"
        ),
        "groups": results,
    }
    if cell is not None:
        result["cell"] = cell
    return result


def summarize(lines, row, revision, dirty, cell=None):
    if row == "perf01":
        return summarize_perf01(lines, revision, dirty, cell)
    if not re.fullmatch(r"[0-9a-f]{40}", revision) or dirty not in ("0", "1"):
        raise ValueError("expected a full lowercase source SHA and dirty=0 or 1")
    selected_cell = cell
    expected = (
        expected_groups(row)
        if selected_cell is None
        else selected_groups(row, selected_cell)
    )
    groups = {key: {} for key in expected}
    host_checksums = (
        {key: host_expected_checksum(row, *key) for key in expected}
        if row in {"perf06", "perf07"}
        else {}
    )
    fields = {
        "row",
        "variant",
        "cell",
        "repetition",
        "setup_ns",
        "op_ns",
        "checksum",
        "vm_rss_kb",
        "vm_hwm_kb",
        "revision",
        "dirty",
    }
    numeric = ["repetition", "setup_ns", "op_ns", "checksum", "vm_rss_kb", "vm_hwm_kb"]
    for number, line in enumerate(lines, 1):
        try:
            sample = json.loads(line, object_pairs_hook=unique_object)
            if not isinstance(sample, dict):
                raise ValueError("sample must be a JSON object")
            retention = (
                row == "perf03"
                and isinstance(sample.get("variant"), str)
                and sample["variant"].startswith("retention-")
            )
            extra_fields = {"rss_before_kb", "rss_after_kb"} if retention else set()
            if sample.keys() != fields | extra_fields:
                raise ValueError("sample has missing or unexpected fields")
            if (sample["row"], sample["revision"], sample["dirty"]) != (
                f"BLR-PERF-{row[-2:]}",
                revision,
                dirty,
            ):
                raise ValueError("sample row/source identity differs from driver")
            for field in [*numeric, *sorted(extra_fields)]:
                value = sample[field]
                if value is None and field in {
                    "vm_rss_kb",
                    "vm_hwm_kb",
                    "rss_before_kb",
                    "rss_after_kb",
                }:
                    raise UnavailableEvidence(
                        f"required memory evidence is unavailable: {field}"
                    )
                if type(value) is not int or not 0 <= value < 2**128:
                    raise ValueError(
                        f"{field} must be a present nonnegative integer below 2^128"
                    )
            if sample["vm_hwm_kb"] < sample["vm_rss_kb"]:
                raise ValueError("HWM is less than RSS")
            if not isinstance(sample["variant"], str) or not isinstance(
                sample["cell"], str
            ):
                raise ValueError("variant and cell must be strings")
            key = (sample["variant"], sample["cell"])
            if key not in expected:
                raise ValueError(f"unexpected matrix group: {key}")
            if host_checksums and sample["checksum"] != host_checksums[key]:
                raise ValueError(
                    f"{row.upper()} checksum differs from the declared fixture"
                )
            if row == "perf06" and sample["variant"] == "map-len-after-drop":
                if sample["op_ns"] != 0:
                    raise ValueError(
                        "map-length observation must not claim operation timing"
                    )
            if row == "perf02":
                polygons = int(
                    sample["cell"].split(",", 1)[0].removeprefix("polygons=")
                )
                if sample["checksum"] != polygons:
                    raise ValueError(
                        "PERF-02 polygon count differs from the declared dimensions"
                    )
            elif row == "perf03":
                grid = int(sample["cell"].split(",")[0].removeprefix("grid="))
                counts = {
                    "verts": grid * grid,
                    "edges": 2 * grid * (grid - 1),
                    "faces": (grid - 1) ** 2,
                }
                count = counts[sample["variant"].split("-")[-1]]
                if retention:
                    count *= int(sample["cell"].split("K=")[1])
                    if sample["op_ns"] != 0:
                        raise ValueError(
                            "retention observation must not claim operation timing"
                        )
                if sample["checksum"] != count:
                    raise ValueError(
                        "PERF-03 element count differs from the declared grid/kind"
                    )
            repetition = sample["repetition"]
            if (
                repetition < 0
                or repetition >= expected[key]
                or repetition in groups[key]
            ):
                raise ValueError("out-of-range or duplicate repetition")
            if row == "perf05" and sample["checksum"] != 1:
                raise ValueError("PERF-05 operator checksum must be exactly 1")
            groups[key][repetition] = sample
        except UnavailableEvidence as error:
            raise UnavailableEvidence(f"line {number}: {error}") from error
        except (ValueError, TypeError) as error:
            raise ValueError(f"line {number}: {error}") from error

    results = []
    checksums = {}
    for (variant, cell), samples in groups.items():
        if len(samples) != expected[(variant, cell)]:
            raise ValueError(
                f"incomplete matrix group {variant}/{cell}: {len(samples)} samples"
            )
        values = list(samples.values())
        checks = {sample["checksum"] for sample in values}
        if len(checks) != 1:
            raise ValueError(f"semantic checksum changed within {variant}/{cell}")
        checksum = checks.pop()
        if row == "perf07":
            if cell in checksums and checksums[cell] != checksum:
                raise ValueError(f"candidate checksum disagrees for {cell}")
            checksums[cell] = checksum
        times = sorted(sample["op_ns"] for sample in values)
        count = len(times)
        results.append(
            {
                "variant": variant,
                "cell": cell,
                "samples": count,
                "checksum": checksum,
                "kind": (
                    "observation"
                    if variant == "map-len-after-drop"
                    or variant.startswith("retention-")
                    else "operation"
                ),
                "op_ns": {
                    "min": times[0],
                    "median": times[count // 2],
                    "p95": times[(95 * count + 99) // 100 - 1],
                    "max": times[-1],
                },
                "setup_ns": sorted({sample["setup_ns"] for sample in values}),
                "max_vm_rss_kb": max(sample["vm_rss_kb"] for sample in values),
                "max_vm_hwm_kb": max(sample["vm_hwm_kb"] for sample in values),
            }
        )
        if row == "perf03" and variant.startswith("retention-"):
            results[-1]["retention_rss_kb"] = {
                "before": values[0]["rss_before_kb"],
                "after": values[0]["rss_after_kb"],
            }
    result = {
        "schema_version": 1,
        "row": row,
        "revision": revision,
        "dirty": dirty,
        "sample_count": sum(expected.values()),
        "percentile_method": "nearest-rank",
        "scope": (
            "raw sample validation; selected native cell; not complete R5 acceptance"
            if selected_cell is not None
            else "raw sample validation; not complete R5 acceptance"
        ),
        "groups": results,
    }
    if selected_cell is not None:
        result["cell"] = selected_cell
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--row",
        choices=["perf01", "perf02", "perf03", "perf04", "perf05", "perf06", "perf07"],
        required=True,
    )
    parser.add_argument("--cell")
    parser.add_argument("--revision", required=True)
    parser.add_argument("--dirty", choices=["0", "1"], required=True)
    parser.add_argument("samples", type=Path)
    args = parser.parse_args()
    try:
        with args.samples.open(encoding="utf-8") as lines:
            result = summarize(lines, args.row, args.revision, args.dirty, args.cell)
    except UnavailableEvidence as error:
        print(f"unavailable performance evidence: {error}", file=sys.stderr)
        return 3
    except (OSError, ValueError) as error:
        print(f"invalid performance samples: {error}", file=sys.stderr)
        return 1
    print(json.dumps(result, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
