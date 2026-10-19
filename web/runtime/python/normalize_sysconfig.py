#!/usr/bin/env python3
"""Normalize owned build roots in generated CPython sysconfig string values."""

from __future__ import annotations

import argparse
import ast
import os
import pathlib
import pprint
import re
import sys

PRIVATE_HOST_PATH = re.compile(
    r"(?:(?<![A-Za-z0-9._-])|(?<=-I)|(?<=-L))(?P<path>/(?:tmp|var/tmp|private/tmp|private/var/tmp|root|"
    r"workspace|workspaces)(?:/[^\s'\"(),;:]+)*|"
    r"/(?:home|Users|mnt|run/user)/[^/\s'\"(),;:]+(?:/[^\s'\"(),;:]+)*)(?=$|[/\s'\";,=:)\]])"
)
ROOT_BOUNDARY = r"(?=$|[/\s'\"=:,;)\]])"


def fail(message: str) -> None:
    raise SystemExit(f"normalize_sysconfig.py: {message}")


def parse_mapping(raw: str) -> tuple[str, str]:
    root, separator, logical = raw.partition("=")
    if not separator or not root.startswith("/") or not logical.startswith("/"):
        fail(f"mapping must be absolute ROOT=PREFIX: {raw!r}")
    root_path = pathlib.Path(os.path.normpath(root))
    logical_path = pathlib.PurePosixPath(os.path.normpath(logical))
    if str(root_path) != root or ".." in root_path.parts or ".." in logical_path.parts:
        fail(
            f"mapping paths must be normalized and contain no parent components: {raw!r}"
        )
    return root, str(logical_path)


def replace_roots(
    text: str, mappings: list[tuple[str, str]], seen: dict[str, int]
) -> str:
    for root, logical in mappings:
        text, count = re.subn(
            re.escape(root) + ROOT_BOUNDARY,
            lambda _match, prefix=logical: prefix,
            text,
        )
        if count:
            seen[root] += count
    return text


def write_preserving_mode(path: pathlib.Path, text: str) -> None:
    mode = path.stat().st_mode & 0o777
    temporary = path.with_name(path.name + ".normalized-tmp")
    if temporary.exists():
        fail(f"refusing to overwrite temporary output: {temporary}")
    temporary.write_text(text, encoding="utf-8")
    temporary.chmod(mode)
    temporary.replace(path)


def normalize_text_files(
    paths: list[pathlib.Path], mappings: list[tuple[str, str]]
) -> int:
    """Normalize build-only text metadata, such as the installed Makefile and python-config."""
    for path in paths:
        seen = {root: 0 for root, _ in mappings}
        original = path.read_text(encoding="utf-8")
        normalized = replace_roots(original, mappings, seen)
        if normalized == original:
            fail(f"expected private paths in {path}, but no normalization occurred")
        remaining = [
            match.group("path") for match in PRIVATE_HOST_PATH.finditer(normalized)
        ]
        if remaining:
            fail(
                f"unmapped private host paths remain in {path}: " + ", ".join(remaining)
            )
        write_preserving_mode(path, normalized)
    print(f"CPYTHON_TEXT_METADATA_NORMALIZED files={len(paths)} roots={len(mappings)}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("module", type=pathlib.Path, nargs="?")
    parser.add_argument(
        "--map", action="append", required=True, dest="maps", metavar="ROOT=PREFIX"
    )
    parser.add_argument("--expect-root", action="append", default=[], metavar="ROOT")
    parser.add_argument(
        "--text",
        action="append",
        default=[],
        type=pathlib.Path,
        metavar="FILE",
        help="normalize a plain-text metadata file instead of the sysconfig module",
    )
    args = parser.parse_args()

    mappings = [parse_mapping(raw) for raw in args.maps]
    if len({root for root, _ in mappings}) != len(mappings):
        fail("duplicate source roots")
    mappings.sort(key=lambda item: len(item[0]), reverse=True)
    if args.text:
        if args.module is not None or args.expect_root:
            fail("--text cannot be combined with a sysconfig module or --expect-root")
        return normalize_text_files(args.text, mappings)
    if args.module is None:
        fail("a sysconfig module or at least one --text file is required")

    source = args.module.read_text(encoding="utf-8")
    try:
        tree = ast.parse(source, filename=str(args.module))
    except SyntaxError as error:
        fail(f"invalid generated module: {error}")
    if len(tree.body) != 1 or not isinstance(tree.body[0], ast.Assign):
        fail("expected one assignment to build_time_vars")
    assignment = tree.body[0]
    if (
        len(assignment.targets) != 1
        or not isinstance(assignment.targets[0], ast.Name)
        or assignment.targets[0].id != "build_time_vars"
    ):
        fail("expected one assignment to build_time_vars")
    try:
        values = ast.literal_eval(assignment.value)
    except (ValueError, TypeError, SyntaxError) as error:
        fail(f"build_time_vars must be a literal: {error}")
    if not isinstance(values, dict) or not all(isinstance(key, str) for key in values):
        fail("build_time_vars must be a dictionary with string keys")

    seen = {root: 0 for root, _ in mappings}
    output: dict[str, object] = {}
    changed_values = 0
    for key, value in values.items():
        if not isinstance(value, str):
            output[key] = value
            continue
        normalized = replace_roots(value, mappings, seen)
        if normalized != value:
            changed_values += 1
        output[key] = normalized

    if changed_values == 0:
        fail("expected private path values, but no normalization occurred")
    missing = [root for root in args.expect_root if seen.get(root, 0) == 0]
    if missing:
        fail(
            "expected path values for required roots, found none: " + ", ".join(missing)
        )
    remaining = [
        f"{key}={match.group('path')}"
        for key, value in output.items()
        if isinstance(value, str)
        for match in PRIVATE_HOST_PATH.finditer(value)
    ]
    if remaining:
        fail("unmapped private host paths remain: " + ", ".join(remaining))

    generated = (
        "build_time_vars = "
        + pprint.pformat(output, sort_dicts=False, width=100)
        + "\n"
    )
    check_tree = ast.parse(generated)
    check_values = ast.literal_eval(check_tree.body[0].value)
    if list(check_values) != list(values):
        fail("normalization changed sysconfig key order")
    if any(type(check_values[key]) is not type(values[key]) for key in values):
        fail("normalization changed sysconfig value types")
    if check_values != output:
        fail("generated normalized sysconfig failed value round-trip")

    write_preserving_mode(args.module, generated)
    print(f"CPYTHON_SYSCONFIG_NORMALIZED values={changed_values} roots={len(mappings)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
