#!/usr/bin/env python3
"""Adversarial fixture for the trusted persistent-runner policy.

The workflows intentionally repeat two exact ``runs-on`` forms per condition.  Keep this
fixture dependency-free so it can run before the repository's Python environment
exists and so policy changes cannot silently drift between validation workflows.
"""

from __future__ import annotations

import importlib.util
import json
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
X64_TRUSTED_RUNNERS = ("self-hosted", "Linux", "X64", "ubuntu-latest")
TRUSTED_RUNNERS = ("self-hosted", "Linux")
HOSTED_RUNNERS = ("ubuntu-24.04",)
LEGACY_HOSTED_RUNNERS = ("ubuntu-latest",)
OBSERVED_PERSISTENT_RUNNERS = (
    ("self-hosted", "Linux", "X64", "ubuntu-latest"),
    ("self-hosted", "Linux", "ARM64", "arm64-pool"),
)

_policy_spec = importlib.util.spec_from_file_location(
    "blr_runner_policy", ROOT / "scripts/runner_policy.py"
)
RUNNER_POLICY = importlib.util.module_from_spec(_policy_spec)
_policy_spec.loader.exec_module(RUNNER_POLICY)
TRUSTED_REPOSITORY = RUNNER_POLICY.TRUSTED_REPOSITORY
X64_PINNED_JOBS = RUNNER_POLICY.X64_PINNED_JOBS
RUNS_ON_EXPRESSION = RUNNER_POLICY.PORTABLE_RUNNER
X64_RUNS_ON_EXPRESSION = RUNNER_POLICY.X64_RUNNER
ADVISORY_RUNS_ON_EXPRESSION = RUNNER_POLICY.PORTABLE_ADVISORY_RUNNER
X64_ADVISORY_RUNS_ON_EXPRESSION = RUNNER_POLICY.X64_ADVISORY_RUNNER
TRUSTED_GUARD = RUNNER_POLICY.TRUSTED_RUNNER_CONDITION


@dataclass(frozen=True)
class Event:
    name: str
    repository: str
    private: bool
    ref: str
    fork: bool = False


def labels_match(required: tuple[str, ...], available: tuple[str, ...]) -> bool:
    return all(label in available for label in required)


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


EXPRESSION_TOKEN = re.compile(
    r"\s*(?:(?P<string>'(?:[^']|'')*')|(?P<op>==|!=|&&|\|\||\(|\))"
    r"|(?P<word>[A-Za-z_][\w.]*))"
)


def runs_on_labels(expression: str, event: Event) -> tuple[str, ...]:
    """Evaluate a ``runs-on`` expression the way GitHub Actions does, for the
    subset the selectors use; anything outside that subset raises ``ValueError``."""
    context = {
        "github.repository": event.repository,
        "github.event.repository.private": event.private,
        "github.event_name": event.name,
        "github.ref": event.ref,
    }
    if not (expression.startswith("${{") and expression.endswith("}}")):
        raise ValueError(f"not an expression: {expression}")
    body, tokens, at = expression[3:-2].strip(), [], 0
    while at < len(body):
        match = EXPRESSION_TOKEN.match(body, at)
        if match is None or match.end() == at:
            raise ValueError(f"unsupported expression text at {body[at:]!r}")
        tokens.append((match.lastgroup, match[match.lastgroup]))
        at = match.end()
    position = 0

    def take(kind: str, text: str | None = None) -> str:
        nonlocal position
        if position >= len(tokens) or tokens[position][0] != kind:
            raise ValueError(f"expected {text or kind} in {body!r}")
        if text is not None and tokens[position][1] != text:
            raise ValueError(f"expected {text} in {body!r}")
        position += 1
        return tokens[position - 1][1]

    def peek(text: str) -> bool:
        return position < len(tokens) and tokens[position] == ("op", text)

    def primary() -> object:
        if peek("("):
            take("op", "(")
            value = disjunction()
            take("op", ")")
            return value
        if position < len(tokens) and tokens[position][0] == "string":
            return take("string")[1:-1].replace("''", "'")
        word = take("word")
        if word in ("true", "false"):
            return word == "true"
        if word == "fromJSON":
            take("op", "(")
            value = json.loads(take("string")[1:-1].replace("''", "'"))
            take("op", ")")
            return value
        if word not in context:
            raise ValueError(f"unsupported context {word}")
        return context[word]

    def comparison() -> object:
        left = primary()
        for operator in ("==", "!="):
            if peek(operator):
                take("op", operator)
                right = primary()
                if type(left) is not type(right) or isinstance(left, list):
                    raise ValueError(f"unsupported comparison in {body!r}")
                # GitHub compares strings case-insensitively.
                if isinstance(left, str):
                    left, right = left.casefold(), right.casefold()
                return (left == right) is (operator == "==")
        return left

    def conjunction() -> object:
        value = comparison()
        while peek("&&"):
            take("op", "&&")
            right = comparison()
            value = right if value else value
        return value

    def disjunction() -> object:
        value = conjunction()
        while peek("||"):
            take("op", "||")
            right = conjunction()
            value = value if value else right
        return value

    result = disjunction()
    if position != len(tokens):
        raise ValueError(f"trailing expression text in {body!r}")
    if not (isinstance(result, list) and all(isinstance(x, str) for x in result)):
        raise ValueError(f"runs-on expression did not yield labels: {result!r}")
    return tuple(result)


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


def assert_workflow_runner_policy(
    text: str, workflow: str, expected_jobs: int
) -> set[str]:
    runners = re.findall(r"(?m)^    runs-on: (.*?)\s*$", text)
    require(
        len(runners) == expected_jobs, f"{workflow}: expected {expected_jobs} runners"
    )
    checked = set()
    for match in re.finditer(
        r"(?ms)^  ([\w-]+):\n(.*?)(?=^  [\w-]+:|\Z)", text.split("\njobs:\n", 1)[1]
    ):
        expressions = re.findall(r"(?m)^    runs-on: (.*?)\s*$", match[2])
        require(len(expressions) == 1, f"{workflow}/{match[1]}: expected one runner")
        assert_job_runner_policy(workflow, match[1], expressions[0])
        checked.add(match[1])
    require(len(checked) == expected_jobs, f"{workflow}: job parsing missed a runner")
    return checked


def assert_workflow_expressions() -> None:
    jobs = set()
    for path, expected_jobs in WORKFLOWS:
        text = path.read_text(encoding="utf-8")
        checked = assert_workflow_runner_policy(text, path.name, expected_jobs)
        jobs.update((path.name, job) for job in checked)
    # A pin that names no checked job would leave its real job free to go portable.
    stale = sorted(X64_PINNED_JOBS - jobs)
    require(not stale, f"X64 pins name no checked job: {stale}")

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


def assert_event_matrix(
    selectors: tuple[tuple[str, bool, tuple[str, ...]], ...] = (
        (RUNS_ON_EXPRESSION, False, TRUSTED_RUNNERS),
        (X64_RUNS_ON_EXPRESSION, False, X64_TRUSTED_RUNNERS),
        (ADVISORY_RUNS_ON_EXPRESSION, True, TRUSTED_RUNNERS),
        (X64_ADVISORY_RUNS_ON_EXPRESSION, True, X64_TRUSTED_RUNNERS),
    ),
) -> None:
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
        (
            "trusted repository made public, main push",
            Event("push", TRUSTED_REPOSITORY, False, "refs/heads/main"),
            False,
            False,
        ),
        (
            "trusted repository made public, main dispatch",
            Event("workflow_dispatch", TRUSTED_REPOSITORY, False, "refs/heads/main"),
            False,
            False,
        ),
        (
            "other private repository, main push",
            Event("push", "example-org/other_private", True, "refs/heads/main"),
            False,
            False,
        ),
        (
            "other private repository, main schedule",
            Event("schedule", "example-org/other_private", True, "refs/heads/main"),
            False,
            False,
        ),
        *(
            (
                f"private main {name}",
                Event(name, TRUSTED_REPOSITORY, True, "refs/heads/main"),
                False,
                False,
            )
            for name in ("release", "workflow_run", "merge_group", "pull_request")
        ),
    )
    for name, event, persistent, advisory_persistent in cases:
        for expression, advisory, trusted in selectors:
            allowed = advisory_persistent if advisory else persistent
            actual = runs_on_labels(expression, event)
            expected = trusted if allowed else HOSTED_RUNNERS
            require(
                actual == expected,
                f"{name} (advisory={advisory}): expected {expected}, got {actual}",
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


def assert_matrix_rejects_weakened_selectors() -> None:
    """Each trust clause is load-bearing: dropping or loosening one must fail the matrix."""
    mutants = {
        "visibility clause dropped": (
            "github.event.repository.private == true && ",
            "",
        ),
        "repository clause dropped": (
            "github.repository == 'AndrejOrsula/blr' && ",
            "",
        ),
        "ref clause dropped": (
            "&& (github.ref == 'refs/heads/main' || github.ref == 'refs/heads/dev') ",
            "",
        ),
        "event clause widened": (
            "(github.event_name == 'push' || github.event_name == 'workflow_dispatch')",
            "(github.event_name == 'push' || github.event_name != 'workflow_dispatch')",
        ),
    }
    for label, (old, new) in mutants.items():
        mutant = RUNS_ON_EXPRESSION.replace(old, new)
        require(mutant != RUNS_ON_EXPRESSION, f"mutant '{label}' changed nothing")
        try:
            assert_event_matrix(((mutant, False, TRUSTED_RUNNERS),))
        except AssertionError:
            continue
        raise AssertionError(f"event matrix accepted a selector with its {label}")


def main() -> int:
    try:
        assert_workflow_expressions()
        assert_event_matrix()
        assert_matrix_rejects_weakened_selectors()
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
