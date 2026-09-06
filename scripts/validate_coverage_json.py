#!/usr/bin/env python3
"""Validate the nonzero coverage metric in a cargo-llvm-cov JSON report.

The coverage jobs use this checked-in validator instead of relying on a hosted
runner executable such as ``jq``.  It intentionally validates only the stable
JSON envelope and the selected metric; report percentages are informational and
are not a repository-wide threshold.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any


class CoverageJsonError(ValueError):
    """Raised when a coverage report does not have the expected shape."""


def reject_duplicate_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """Reject duplicate object keys instead of silently accepting the last one."""

    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise CoverageJsonError(f"duplicate JSON object key {key!r}")
        result[key] = value
    return result


def reject_nonstandard_constant(value: str) -> Any:
    """Reject JSON extensions such as NaN and Infinity."""

    raise CoverageJsonError(f"non-standard JSON constant {value!r}")


def load_report(path: Path) -> dict[str, Any]:
    """Load one strict JSON object from ``path``."""

    try:
        with path.open(encoding="utf-8") as report_file:
            report = json.load(
                report_file,
                object_pairs_hook=reject_duplicate_keys,
                parse_constant=reject_nonstandard_constant,
            )
    except (OSError, UnicodeError, json.JSONDecodeError, CoverageJsonError) as error:
        raise CoverageJsonError(f"cannot parse {path}: {error}") from error

    if not isinstance(report, dict):
        raise CoverageJsonError("JSON root must be an object")
    return report


def nonzero_metric_count(report: dict[str, Any], metric_name: str) -> int:
    """Return the aggregate count for ``metric_name`` after shape validation."""

    data = report.get("data")
    if not isinstance(data, list) or not data:
        raise CoverageJsonError("data must be a non-empty array")

    total_count = 0
    for index, entry in enumerate(data):
        if not isinstance(entry, dict):
            raise CoverageJsonError(f"data[{index}] must be an object")
        totals = entry.get("totals")
        if not isinstance(totals, dict):
            raise CoverageJsonError(f"data[{index}].totals must be an object")
        metric = totals.get(metric_name)
        if not isinstance(metric, dict):
            raise CoverageJsonError(
                f"data[{index}].totals.{metric_name} must be an object"
            )
        count = metric.get("count")
        if isinstance(count, bool) or not isinstance(count, int) or count < 0:
            raise CoverageJsonError(
                f"data[{index}].totals.{metric_name}.count must be a non-negative integer"
            )
        total_count += count

    if total_count == 0:
        raise CoverageJsonError(
            f"aggregate {metric_name}.count must be greater than zero"
        )
    return total_count


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("metric", choices=("line", "branch"))
    parser.add_argument("report", type=Path)
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    metric_name = {"line": "lines", "branch": "branches"}[args.metric]
    try:
        report = load_report(args.report)
        count = nonzero_metric_count(report, metric_name)
    except CoverageJsonError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    print(f"{args.metric} coverage JSON valid: {count} total {metric_name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
