#!/usr/bin/env python3
"""Adversarial fixture for the trusted persistent-runner policy.

The workflows intentionally repeat two exact ``runs-on`` forms per condition.  Keep this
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
    (ROOT / ".github/workflows/advisory.yml", 5),
)
PAGES_WORKFLOW = ROOT / ".github/workflows/pages.yml"
TRUSTED_REPOSITORY = "AndrejOrsula/blr"
TRUSTED_REFS = {"refs/heads/main", "refs/heads/dev"}
TRUSTED_EVENTS = {"push", "workflow_dispatch"}
ADVISORY_EVENTS = {"workflow_dispatch", "schedule"}
X64_TRUSTED_RUNNERS = ("self-hosted", "Linux", "X64", "ubuntu-latest")
TRUSTED_RUNNERS = ("self-hosted", "Linux")
X64_PINNED_JOBS = {
    ("docker.yml", "docker"),  # Docker daemon and Buildx; Dockerfile targets amd64.
    ("pre-commit.yml", "pre-commit"),  # The hadolint hook runs Docker.
    ("advisory.yml", "pip-audit"),  # Hashed requirements lack aarch64 wheels.
    ("rust.yml", "cargo"),  # tooling_contract tests need Docker and X11.
    ("rust.yml", "coverage-line"),  # Runs the same tests.
    ("rust.yml", "coverage-branch"),  # Runs the same tests.
}
HOSTED_RUNNERS = ("ubuntu-24.04",)
LEGACY_HOSTED_RUNNERS = ("ubuntu-latest",)
OBSERVED_PERSISTENT_RUNNERS = (
    ("self-hosted", "Linux", "X64", "ubuntu-latest"),
    ("self-hosted", "Linux", "ARM64", "arm64-pool"),
)

# Keep this byte-for-byte equal to each workflow's expression after YAML has
# parsed it. The expression uses fromJSON so runs-on receives a label array.
RUNS_ON_EXPRESSION = (
    "${{ github.repository == 'AndrejOrsula/blr' && github.event.repository.private == true "
    "&& (github.event_name == 'push' || github.event_name == 'workflow_dispatch') "
    "&& (github.ref == 'refs/heads/main' || github.ref == 'refs/heads/dev') "
    '&& fromJSON(\'["self-hosted","Linux"]\') '
    "|| fromJSON('[\"ubuntu-24.04\"]') }}"
)
# The X64 and portable forms differ only in their trusted label array.
X64_RUNS_ON_EXPRESSION = RUNS_ON_EXPRESSION.replace(
    '["self-hosted","Linux"]', '["self-hosted","Linux","X64","ubuntu-latest"]'
)
ADVISORY_RUNS_ON_EXPRESSION = RUNS_ON_EXPRESSION.replace(
    "github.event_name == 'push' || github.event_name == 'workflow_dispatch'",
    "github.event_name == 'workflow_dispatch' || github.event_name == 'schedule'",
)
X64_ADVISORY_RUNS_ON_EXPRESSION = ADVISORY_RUNS_ON_EXPRESSION.replace(
    '["self-hosted","Linux"]', '["self-hosted","Linux","X64","ubuntu-latest"]'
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


def selects_persistent_runner(event: Event, advisory: bool = False) -> bool:
    return (
        event.repository == TRUSTED_REPOSITORY
        and event.private
        and event.name in (ADVISORY_EVENTS if advisory else TRUSTED_EVENTS)
        and event.ref in TRUSTED_REFS
    )


def expected_runner(
    event: Event, trusted: tuple[str, ...], advisory: bool = False
) -> tuple[str, ...]:
    return trusted if selects_persistent_runner(event, advisory) else HOSTED_RUNNERS


def labels_match(required: tuple[str, ...], available: tuple[str, ...]) -> bool:
    return all(label in available for label in required)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def assert_job_runner_policy(workflow: str, job: str, expression: str) -> None:
    if workflow not in {path.name for path, _ in WORKFLOWS}:
        require(
            expression == "ubuntu-24.04", "unnamed workflow must use hosted literal"
        )
        return
    portable, x64 = (
        (ADVISORY_RUNS_ON_EXPRESSION, X64_ADVISORY_RUNS_ON_EXPRESSION)
        if workflow == "advisory.yml"
        else (RUNS_ON_EXPRESSION, X64_RUNS_ON_EXPRESSION)
    )
    require(
        expression in (portable, x64), f"{workflow}/{job}: non-exact runner selector"
    )
    if (workflow, job) in X64_PINNED_JOBS:
        require(expression == x64, f"{workflow}/{job}: X64 selector required")


def assert_workflow_runner_policy(text: str, workflow: str, expected_jobs: int) -> None:
    runners = re.findall(r"(?m)^    runs-on: (.*?)\s*$", text)
    require(
        len(runners) == expected_jobs, f"{workflow}: expected {expected_jobs} runners"
    )
    checked = 0
    for match in re.finditer(
        r"(?ms)^  ([\w-]+):\n(.*?)(?=^  [\w-]+:|\Z)", text.split("\njobs:\n", 1)[1]
    ):
        expressions = re.findall(r"(?m)^    runs-on: (.*?)\s*$", match[2])
        require(len(expressions) == 1, f"{workflow}/{match[1]}: expected one runner")
        assert_job_runner_policy(workflow, match[1], expressions[0])
        checked += 1
    require(checked == expected_jobs, f"{workflow}: job parsing missed a runner")


def assert_workflow_expressions() -> None:
    for path, expected_jobs in WORKFLOWS:
        text = path.read_text(encoding="utf-8")
        assert_workflow_runner_policy(text, path.name, expected_jobs)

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
            False,
        ),
        (
            "private dev push",
            Event("push", TRUSTED_REPOSITORY, True, "refs/heads/dev"),
            True,
            False,
        ),
        (
            "private main dispatch",
            Event("workflow_dispatch", TRUSTED_REPOSITORY, True, "refs/heads/main"),
            True,
            True,
        ),
        (
            "private dev dispatch",
            Event("workflow_dispatch", TRUSTED_REPOSITORY, True, "refs/heads/dev"),
            True,
            True,
        ),
        (
            "private feature push",
            Event("push", TRUSTED_REPOSITORY, True, "refs/heads/feature"),
            False,
            False,
        ),
        (
            "private feature dispatch",
            Event("workflow_dispatch", TRUSTED_REPOSITORY, True, "refs/heads/feature"),
            False,
            False,
        ),
        (
            "private tag push",
            Event("push", TRUSTED_REPOSITORY, True, "refs/tags/v1.0.0"),
            False,
            False,
        ),
        (
            "private same-repo PR",
            Event("pull_request", TRUSTED_REPOSITORY, True, "refs/pull/7/merge"),
            False,
            False,
        ),
        (
            "private fork PR",
            Event("pull_request", TRUSTED_REPOSITORY, True, "refs/pull/8/merge", True),
            False,
            False,
        ),
        (
            "public main push",
            Event("push", "AndrejOrsula/blr", False, "refs/heads/main"),
            False,
            False,
        ),
        (
            "public main dispatch",
            Event("workflow_dispatch", "AndrejOrsula/blr", False, "refs/heads/main"),
            False,
            False,
        ),
        (
            "public fork PR",
            Event("pull_request", "AndrejOrsula/blr", False, "refs/pull/9/merge", True),
            False,
            False,
        ),
        (
            "private scheduled main",
            Event("schedule", TRUSTED_REPOSITORY, True, "refs/heads/main"),
            False,
            True,
        ),
        (
            "private scheduled dev",
            Event("schedule", TRUSTED_REPOSITORY, True, "refs/heads/dev"),
            False,
            True,
        ),
        (
            "private scheduled feature",
            Event("schedule", TRUSTED_REPOSITORY, True, "refs/heads/feature"),
            False,
            False,
        ),
        (
            "public scheduled main",
            Event("schedule", "AndrejOrsula/blr", False, "refs/heads/main"),
            False,
            False,
        ),
    )
    for name, event, persistent, advisory_persistent in cases:
        for advisory, allowed in ((False, persistent), (True, advisory_persistent)):
            require(
                selects_persistent_runner(event, advisory) is allowed,
                f"{name} (advisory={advisory}): trust decision drift",
            )
            for trusted in (TRUSTED_RUNNERS, X64_TRUSTED_RUNNERS):
                actual = expected_runner(event, trusted, advisory)
                expected = trusted if allowed else HOSTED_RUNNERS
                require(
                    actual == expected, f"{name}: expected {expected}, got {actual}"
                )
                if not allowed:
                    for available in OBSERVED_PERSISTENT_RUNNERS:
                        require(
                            not labels_match(actual, available),
                            f"{name}: hosted fallback matches persistent labels {available}",
                        )

    require(
        labels_match(LEGACY_HOSTED_RUNNERS, OBSERVED_PERSISTENT_RUNNERS[0]),
        "fixture must reproduce the observed ubuntu-latest label collision",
    )
    for available in OBSERVED_PERSISTENT_RUNNERS:
        require(
            not labels_match(HOSTED_RUNNERS, available),
            f"ubuntu-24.04 fallback matches persistent labels {available}",
        )
        require(
            labels_match(TRUSTED_RUNNERS, available),
            f"portable selector misses persistent labels {available}",
        )
    require(
        not labels_match(X64_TRUSTED_RUNNERS, OBSERVED_PERSISTENT_RUNNERS[1]),
        "X64 selector matches the ARM64 pool",
    )


def assert_selector_cases() -> None:
    for path, count in WORKFLOWS:
        text = path.read_text(encoding="utf-8")
        # X64 remains approved for every job, including all portable consumers.
        assert_workflow_runner_policy(
            text.replace(RUNS_ON_EXPRESSION, X64_RUNS_ON_EXPRESSION).replace(
                ADVISORY_RUNS_ON_EXPRESSION, X64_ADVISORY_RUNS_ON_EXPRESSION
            ),
            path.name,
            count,
        )
        portable = (
            ADVISORY_RUNS_ON_EXPRESSION
            if path.name == "advisory.yml"
            else RUNS_ON_EXPRESSION
        )
        assert_job_runner_policy(path.name, "non-pinned", portable)

    def rejected(workflow: str, job: str, expression: str) -> None:
        try:
            assert_job_runner_policy(workflow, job, expression)
        except AssertionError:
            return
        raise AssertionError(
            f"{workflow}/{job}: accepted forbidden selector {expression}"
        )

    for workflow, job in sorted(X64_PINNED_JOBS):
        rejected(
            workflow,
            job,
            (
                ADVISORY_RUNS_ON_EXPRESSION
                if workflow == "advisory.yml"
                else RUNS_ON_EXPRESSION
            ),
        )
    for path, _ in WORKFLOWS:
        if path.name != "advisory.yml":
            for expression in (
                ADVISORY_RUNS_ON_EXPRESSION,
                X64_ADVISORY_RUNS_ON_EXPRESSION,
            ):
                rejected(path.name, "non-pinned", expression)
        else:
            for expression in (RUNS_ON_EXPRESSION, X64_RUNS_ON_EXPRESSION):
                rejected(path.name, "non-pinned", expression)
        for expression in (
            RUNS_ON_EXPRESSION,
            X64_RUNS_ON_EXPRESSION,
            ADVISORY_RUNS_ON_EXPRESSION,
            X64_ADVISORY_RUNS_ON_EXPRESSION,
        ):
            rejected("unknown.yml", "check", expression)
        approved = (
            ADVISORY_RUNS_ON_EXPRESSION
            if path.name == "advisory.yml"
            else RUNS_ON_EXPRESSION
        )
        for expression in (
            "[self-hosted, Linux]",
            "[self-hosted, Linux, X64, ubuntu-latest]",
            approved.replace("ubuntu-24.04", "ubuntu-latest"),
            approved.replace(" && fromJSON", "  && fromJSON"),
            (
                approved.replace(" || github.event_name == 'schedule'", "")
                if path.name == "advisory.yml"
                else "ubuntu-24.04"
            ),
        ):
            rejected(path.name, "non-pinned", expression)


def main() -> int:
    try:
        assert_workflow_expressions()
        assert_event_matrix()
        assert_selector_cases()
    except AssertionError as error:
        print(f"runner policy fixture: FAIL: {error}", file=sys.stderr)
        return 1
    print(
        f"runner selector cases: PASS (both forms, {len(X64_PINNED_JOBS)} X64 pins, advisory confinement, both persistent pools)"
    )
    print("runner policy fixture: PASS (exact expression and event/ref matrix)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
