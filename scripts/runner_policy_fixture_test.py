#!/usr/bin/env python3
"""Adversarial fixture for the trusted persistent-runner policy.

The workflows intentionally repeat one exact ``runs-on`` expression.  Keep this
fixture dependency-free so it can run before the repository's Python environment
exists and so policy changes cannot silently drift between validation workflows.
"""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = (
    (ROOT / ".github/workflows/rust.yml", 7),
    (ROOT / ".github/workflows/docker.yml", 1),
    (ROOT / ".github/workflows/pre-commit.yml", 1),
    (ROOT / ".github/workflows/web.yml", 2),
)
PAGES_WORKFLOW = ROOT / ".github/workflows/pages.yml"
TRUSTED_REPOSITORY = "AndrejOrsula/blr"
TRUSTED_REFS = {"refs/heads/main", "refs/heads/dev"}
TRUSTED_EVENTS = {"push", "workflow_dispatch"}
TRUSTED_RUNNERS = ("self-hosted", "Linux", "X64", "ubuntu-latest")
HOSTED_RUNNERS = ("ubuntu-24.04",)
LEGACY_HOSTED_RUNNERS = ("ubuntu-latest",)
OBSERVED_PERSISTENT_RUNNERS = ("self-hosted", "Linux", "X64", "ubuntu-latest")

# Keep this byte-for-byte equal to each workflow's expression after YAML has
# parsed it. The expression uses fromJSON so runs-on receives a label array.
RUNS_ON_EXPRESSION = (
    "${{ github.repository == 'AndrejOrsula/blr' && github.event.repository.private == true "
    "&& (github.event_name == 'push' || github.event_name == 'workflow_dispatch') "
    "&& (github.ref == 'refs/heads/main' || github.ref == 'refs/heads/dev') "
    '&& fromJSON(\'["self-hosted","Linux","X64","ubuntu-latest"]\') '
    "|| fromJSON('[\"ubuntu-24.04\"]') }}"
)
TRUSTED_GUARD = (
    "${{ github.repository == 'AndrejOrsula/blr' && github.event.repository.private == true "
    "&& (github.event_name == 'push' || github.event_name == 'workflow_dispatch') "
    "&& (github.ref == 'refs/heads/main' || github.ref == 'refs/heads/dev') }}"
)


@dataclass(frozen=True)
class Event:
    name: str
    repository: str
    private: bool
    ref: str
    fork: bool = False


def selects_persistent_runner(event: Event) -> bool:
    return (
        event.repository == TRUSTED_REPOSITORY
        and event.private
        and event.name in TRUSTED_EVENTS
        and event.ref in TRUSTED_REFS
    )


def expected_runner(event: Event) -> tuple[str, ...]:
    return TRUSTED_RUNNERS if selects_persistent_runner(event) else HOSTED_RUNNERS


def labels_match(required: tuple[str, ...], available: tuple[str, ...]) -> bool:
    return all(label in available for label in required)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def assert_workflow_expressions() -> None:
    runs_on_line = re.compile(r"(?m)^\s+runs-on:\s*(.*?)\s*$")
    for path, expected_jobs in WORKFLOWS:
        text = path.read_text(encoding="utf-8")
        expressions = runs_on_line.findall(text)
        require(
            len(expressions) == expected_jobs,
            f"{path}: expected {expected_jobs} runs-on entries, found {len(expressions)}",
        )
        require(
            all(expression == RUNS_ON_EXPRESSION for expression in expressions),
            f"{path}: every job must use the exact trusted-hosted runs-on expression",
        )
        require(
            "runs-on: [self-hosted" not in text,
            f"{path}: literal persistent runner bypass",
        )

    rust = (ROOT / ".github/workflows/rust.yml").read_text(encoding="utf-8")
    cache_step = re.search(
        r"(?ms)^\s+- uses: Swatinem/rust-cache@[^\n]+\n(?P<body>.*?)(?=^\s+- uses:|^\s+- name:|\Z)",
        rust,
    )
    require(cache_step is not None, "rust.yml: expected the existing Rust cache step")
    require(
        f"if: {TRUSTED_GUARD}" in cache_step.group("body"),
        "rust.yml: persistent cache must be inaccessible to untrusted workflows",
    )

    pages = PAGES_WORKFLOW.read_text(encoding="utf-8")
    pages_runners = re.findall(r"(?m)^\s+runs-on:\s*(.*?)\s*$", pages)
    require(
        pages_runners == ["ubuntu-24.04", "ubuntu-24.04"],
        "pages.yml: build and deploy must use hosted ubuntu-24.04",
    )


def assert_event_matrix() -> None:
    cases = (
        (
            "private main push",
            Event("push", TRUSTED_REPOSITORY, True, "refs/heads/main"),
            True,
        ),
        (
            "private dev push",
            Event("push", TRUSTED_REPOSITORY, True, "refs/heads/dev"),
            True,
        ),
        (
            "private main dispatch",
            Event("workflow_dispatch", TRUSTED_REPOSITORY, True, "refs/heads/main"),
            True,
        ),
        (
            "private dev dispatch",
            Event("workflow_dispatch", TRUSTED_REPOSITORY, True, "refs/heads/dev"),
            True,
        ),
        (
            "private feature push",
            Event("push", TRUSTED_REPOSITORY, True, "refs/heads/feature"),
            False,
        ),
        (
            "private feature dispatch",
            Event("workflow_dispatch", TRUSTED_REPOSITORY, True, "refs/heads/feature"),
            False,
        ),
        (
            "private tag push",
            Event("push", TRUSTED_REPOSITORY, True, "refs/tags/v1.0.0"),
            False,
        ),
        (
            "private same-repo PR",
            Event("pull_request", TRUSTED_REPOSITORY, True, "refs/pull/7/merge"),
            False,
        ),
        (
            "private fork PR",
            Event("pull_request", TRUSTED_REPOSITORY, True, "refs/pull/8/merge", True),
            False,
        ),
        (
            "public main push",
            Event("push", "AndrejOrsula/blr", False, "refs/heads/main"),
            False,
        ),
        (
            "public main dispatch",
            Event("workflow_dispatch", "AndrejOrsula/blr", False, "refs/heads/main"),
            False,
        ),
        (
            "public fork PR",
            Event("pull_request", "AndrejOrsula/blr", False, "refs/pull/9/merge", True),
            False,
        ),
        (
            "private scheduled main",
            Event("schedule", TRUSTED_REPOSITORY, True, "refs/heads/main"),
            False,
        ),
    )
    for name, event, persistent in cases:
        require(
            selects_persistent_runner(event) is persistent,
            f"{name}: trust decision drift",
        )
        actual = expected_runner(event)
        expected = TRUSTED_RUNNERS if persistent else HOSTED_RUNNERS
        require(actual == expected, f"{name}: expected {expected}, got {actual}")
        if not persistent:
            require(
                not labels_match(actual, OBSERVED_PERSISTENT_RUNNERS),
                f"{name}: hosted fallback matches the observed persistent runner",
            )

    require(
        labels_match(LEGACY_HOSTED_RUNNERS, OBSERVED_PERSISTENT_RUNNERS),
        "fixture must reproduce the observed ubuntu-latest label collision",
    )
    require(
        not labels_match(HOSTED_RUNNERS, OBSERVED_PERSISTENT_RUNNERS),
        "ubuntu-24.04 fallback still matches the observed persistent runner",
    )


def main() -> int:
    try:
        assert_workflow_expressions()
        assert_event_matrix()
    except AssertionError as error:
        print(f"runner policy fixture: FAIL: {error}", file=sys.stderr)
        return 1
    print("runner policy fixture: PASS (exact expression and event/ref matrix)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
