#!/usr/bin/env python3
"""Semantic supply-chain checks used by ``check_supply_chain.sh``.

The host gate deliberately does not download a parser.  PyYAML is an explicit
runtime prerequisite: an unavailable or too-old parser is an error, never a
reason to fall back to a text scan.  The loader below keeps YAML merge support,
but removes YAML 1.1 scalar coercions so quoted and unquoted keys have the same
meaning for duplicate-key detection.  Workflows may not use merge keys:
GitHub Actions supports anchors and aliases but not ``<<``.
"""

from __future__ import annotations

import importlib.util
import re
import shlex
import sys
from pathlib import Path
from typing import Iterable

try:
    import yaml
    from yaml.constructor import ConstructorError
    from yaml.nodes import MappingNode, Node, ScalarNode, SequenceNode
except Exception as error:  # pragma: no cover - exercised by the shell gate
    print(
        "ERROR: strict supply-chain YAML parser unavailable: "
        f"{error}. Install the repository-approved PyYAML runtime before running "
        "this gate; no parser fallback is permitted.",
        file=sys.stderr,
    )
    raise SystemExit(2)


def load_runner_policy():
    """Load the sibling ``runner_policy.py`` by path; callers may import this file by path."""
    path = Path(__file__).resolve().with_name("runner_policy.py")
    spec = importlib.util.spec_from_file_location("blr_runner_policy", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


RUNNER_POLICY = load_runner_policy()


def version_tuple(value: str) -> tuple[int, ...]:
    try:
        return tuple(int(part) for part in value.split("."))
    except ValueError:
        return ()


if version_tuple(getattr(yaml, "__version__", "")) < (5, 4, 1):
    print(
        "ERROR: strict supply-chain YAML parser requires PyYAML >= 5.4.1; "
        f"found {getattr(yaml, '__version__', '<unknown>')}",
        file=sys.stderr,
    )
    raise SystemExit(2)


MERGE_TAG = "tag:yaml.org,2002:merge"


class StrictLoader(yaml.SafeLoader):
    """Safe loader with YAML merge support and duplicate-key rejection."""

    # PyYAML's default resolver follows YAML 1.1 and turns ``on`` into a bool.
    # Retain only the merge resolver: workflow policy values are strings, and
    # this makes quoted/unquoted key spellings compare semantically.
    yaml_implicit_resolvers = {
        key: [entry for entry in entries if entry[0] == MERGE_TAG]
        for key, entries in yaml.SafeLoader.yaml_implicit_resolvers.items()
        if any(entry[0] == MERGE_TAG for entry in entries)
    }

    def construct_mapping(self, node: Node, deep: bool = False) -> dict[object, object]:
        if not isinstance(node, MappingNode):
            raise ConstructorError(
                None,
                None,
                "expected a mapping",
                node.start_mark,
            )
        self.flatten_mapping(node)
        result: dict[object, object] = {}
        for key_node, value_node in node.value:
            key = self.construct_object(key_node, deep=deep)
            try:
                duplicate = key in result
            except TypeError as error:
                raise ConstructorError(
                    "while constructing a mapping",
                    node.start_mark,
                    f"unhashable key: {error}",
                    key_node.start_mark,
                ) from error
            if duplicate:
                raise ConstructorError(
                    "while constructing a mapping",
                    node.start_mark,
                    f"found duplicate key {key!r}",
                    key_node.start_mark,
                )
            result[key] = self.construct_object(value_node, deep=deep)
        return result


SHA_RE = re.compile(r"[0-9a-f]{40}\Z")
TOOLCHAIN_RE = re.compile(
    r"(?:[0-9]+\.[0-9]+\.[0-9]+(?:[+-][0-9A-Za-z.-]+)?|nightly-[0-9]{4}-[0-9]{2}-[0-9]{2})\Z"
)
PYTHON_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+\Z")
REQUIREMENT_NAME_RE = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*\Z")
REQUIREMENT_VERSION_RE = re.compile(r"[0-9]+(?:\.[0-9]+){1,3}(?:[A-Za-z0-9.+-]*)?\Z")
REQUIREMENT_HASH_RE = re.compile(r"--hash=sha256:[0-9a-f]{64}\Z")
ACTION_RE = re.compile(r"([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)@([0-9a-f]{40})\Z")

# These refs were annotated Git tag objects, not commits.  Keep the peeled
# commit identity here so a future update cannot silently restore the tag SHA.
PEELED_ACTIONS = {
    "Swatinem/rust-cache": "d1527c8f67ef9af357290475d4af4b0fab8f12e0",
    "codecov/codecov-action": "fb8b3582c8e4def4969c97caa2f19720cb33a72f",
}
REVIEWED_ACTIONS = {
    "docker/build-push-action": "c3c9e263c25d99ce0380d002d59b67737d91b0dc",
    "dtolnay/rust-toolchain": "39008827e6b4319a349e9a42dfc90579dd25f1ca",
}

# Action inputs pinned to their fail-closed value: (value, required). download-artifact v8
# fails on a digest mismatch and unzips ZIP artifacts, and every upload stays a ZIP
# archive so downloads take that extraction path; an omitted optional input keeps that
# action default. setup-node v5+ caches npm dependencies automatically once package.json
# names npm, so pull-request workflows must disable that cache explicitly. Any other
# spelling, including an expression, is rejected.
ACTION_INPUT_POLICY = {
    "actions/download-artifact": {
        "digest-mismatch": ("error", False),
        "skip-decompress": ("false", False),
    },
    "actions/setup-node": {"package-manager-cache": ("false", True)},
    "actions/upload-artifact": {"archive": ("true", False)},
}

RESOLVER_CARGO_COMMANDS = {
    "build",
    "check",
    "clippy",
    "doc",
    "llvm-cov",
    "metadata",
    "package",
    "publish",
    "pkgid",
    "test",
    "tree",
    "update",
}
ALLOWED_CARGO_COMMANDS_WITHOUT_LOCK = {"deny", "fmt"}
APPROVED_TOOLCHAIN_EXPRESSIONS = {
    "${{ env.MSRV }}",
    "${{ env.STABLE_TOOLCHAIN }}",
    "${{ env.BETA_TOOLCHAIN }}",
    "${{ matrix.toolchain }}",
}
APPROVED_PYTHON_EXPRESSIONS = {"${{ env.PYTHON_VERSION }}"}

PAGES_WORKFLOW_ACTIONS = {
    "actions/configure-pages",
    "actions/deploy-pages",
    "actions/upload-pages-artifact",
}
PAGES_TRIGGER_NAMES = {"pull_request", "workflow_dispatch"}
PAGES_JOB_NAMES = {"build", "deploy"}
PAGES_BUILD_ACTIONS = {
    "actions/checkout",
    "actions/upload-artifact",
}
PAGES_DEPLOY_ACTIONS = {
    "actions/configure-pages",
    "actions/deploy-pages",
    "actions/download-artifact",
    "actions/upload-pages-artifact",
}
RUNNER_POLICY_WORKFLOWS = {
    "advisory.yml",
    "docker.yml",
    "drift.yml",
    "pre-commit.yml",
    "rust.yml",
    "web.yml",
}
# The committed workflows whose trust baseline is pinned by name: each declares
# read-only contents at top level. The validation subset runs untrusted pull
# requests, so it must handle pull_request and never release.
NAMED_WORKFLOWS = RUNNER_POLICY_WORKFLOWS | {"pages.yml", "release.yml"}
PR_VALIDATION_WORKFLOWS = {"docker.yml", "pre-commit.yml", "rust.yml", "web.yml"}
# Credentials the trusted workflows use; a validation workflow must not even
# name one, so a later edit cannot wire it in without changing this policy.
CREDENTIAL_NAMES = {"CARGO_REGISTRY_TOKEN", "GH_PAT", "PYO3_BINDGEN_DEPLOY_KEY"}
RELEASE_GUARD_JOBS = RUNNER_POLICY.RELEASE_GUARD_JOBS
RELEASE_CANDIDATE_JOBS = RUNNER_POLICY.RELEASE_CANDIDATE_JOBS
RELEASE_CANDIDATE_RUNNER = RUNNER_POLICY.RELEASE_CANDIDATE_RUNNER
RELEASE_FORBIDDEN_ACTIONS = ("actions/upload-artifact", "actions/download-artifact")
TRUSTED_RUNNER_CONDITION = RUNNER_POLICY.TRUSTED_RUNNER_CONDITION
HOSTED_FALLBACK_RUNNER = RUNNER_POLICY.X64_RUNNER
PORTABLE_HOSTED_FALLBACK_RUNNER = RUNNER_POLICY.PORTABLE_RUNNER
TRUSTED_RUNNER_EXPRESSIONS = frozenset(
    {HOSTED_FALLBACK_RUNNER, PORTABLE_HOSTED_FALLBACK_RUNNER}
)
X64_PINNED_JOBS = RUNNER_POLICY.X64_PINNED_JOBS
CARGO_ISOLATION_ENV = RUNNER_POLICY.CARGO_ISOLATION_ENV
CARGO_ISOLATION_WORKFLOWS = RUNNER_POLICY_WORKFLOWS | {"release.yml"}
# The advisory exception is confined to advisory.yml; all other workflows keep
# the shared event/ref policy above.
ADVISORY_RUNNER = RUNNER_POLICY.X64_ADVISORY_RUNNER
PORTABLE_ADVISORY_RUNNER = RUNNER_POLICY.PORTABLE_ADVISORY_RUNNER
ADVISORY_RUNNER_EXPRESSIONS = frozenset({ADVISORY_RUNNER, PORTABLE_ADVISORY_RUNNER})
# A workflow outside the named runner policies may select only one of these GitHub-hosted labels,
# written as a single literal.
APPROVED_HOSTED_RUNNERS = frozenset({"ubuntu-24.04"})


class Policy:
    def __init__(self, root: Path) -> None:
        self.root = root
        self.errors: list[str] = []

    def error(self, path: Path, line: int | None, message: str) -> None:
        relative = path.relative_to(self.root)
        location = f":{line}" if line is not None else ""
        self.errors.append(f"{relative}{location}: {message}")

    @staticmethod
    def scalar(node: Node | None) -> str | None:
        return node.value if isinstance(node, ScalarNode) else None

    @staticmethod
    def pairs(node: Node | None) -> Iterable[tuple[Node, Node]]:
        if isinstance(node, MappingNode):
            return node.value
        return ()

    @staticmethod
    def value_for(node: Node | None, wanted: str) -> Node | None:
        for key, value in Policy.pairs(node):
            if isinstance(key, ScalarNode) and key.value == wanted:
                return value
        return None

    @staticmethod
    def comment_on_line(lines: list[str], line: int) -> str:
        """Return a YAML comment outside quotes on the given zero-based line."""

        if line < 0 or line >= len(lines):
            return ""
        text = lines[line]
        quote: str | None = None
        index = 0
        while index < len(text):
            char = text[index]
            if quote == "'":
                if char == "'" and index + 1 < len(text) and text[index + 1] == "'":
                    index += 2
                    continue
                if char == "'":
                    quote = None
            elif quote == '"':
                if char == "\\":
                    index += 2
                    continue
                if char == '"':
                    quote = None
            elif char in {"'", '"'}:
                quote = char
            elif char == "#":
                return text[index + 1 :].strip()
            index += 1
        return ""

    @staticmethod
    def has_release_identity(comment: str) -> bool:
        return bool(comment.strip()) and (
            bool(re.search(r"[0-9]", comment))
            or bool(re.search(r"\b(?:master|stable|tag)\b", comment, re.IGNORECASE))
        )

    def merge_keys(self, path: Path, node: Node) -> None:
        stack, seen = [node], set()
        while stack:
            current = stack.pop()
            if id(current) in seen:
                continue
            seen.add(id(current))
            if isinstance(current, MappingNode):
                for key, value in current.value:
                    if key.tag == MERGE_TAG:
                        self.error(
                            path,
                            key.start_mark.line + 1,
                            "YAML merge key `<<` is not supported by GitHub Actions",
                        )
                    stack.extend((key, value))
            elif isinstance(current, SequenceNode):
                stack.extend(current.value)

    def load(
        self, path: Path, workflow: bool = False
    ) -> tuple[Node | None, str | None]:
        try:
            text = path.read_text(encoding="utf-8")
        except OSError as error:
            self.error(path, None, f"cannot read YAML: {error}")
            return None, None

        loader = StrictLoader(text)
        try:
            node = loader.get_single_node()
            if node is None:
                self.error(path, None, "empty YAML document")
                return None, text
            # Construction flattens merge keys out of the node graph.
            if workflow:
                self.merge_keys(path, node)
            # Construction is separate from node traversal so all duplicate
            # keys, including keys introduced through YAML merges, are checked.
            loader.construct_document(node)
            return node, text
        except yaml.YAMLError as error:
            mark = getattr(error, "problem_mark", None)
            line = mark.line + 1 if mark is not None else None
            self.error(path, line, f"strict YAML parse failed: {error}")
            return None, text
        finally:
            loader.dispose()

    def action(
        self, path: Path, lines: list[str], key: ScalarNode, value: Node
    ) -> str | None:
        line = key.start_mark.line + 1
        raw = self.scalar(value)
        if raw is None:
            self.error(
                path, line, "uses must be a scalar owner/repository@commit reference"
            )
            return None
        match = ACTION_RE.fullmatch(raw.strip())
        if match is None:
            self.error(
                path, line, f"uses must use a full lowercase commit SHA: {raw!r}"
            )
            return None
        action = f"{match.group(1)}/{match.group(2)}"
        revision = match.group(3)
        comment = self.comment_on_line(lines, key.start_mark.line)
        if not self.has_release_identity(comment):
            self.error(
                path,
                line,
                f"{action}@{revision} needs a trailing release/version comment",
            )
        expected = PEELED_ACTIONS.get(action) or REVIEWED_ACTIONS.get(action)
        if expected is not None and revision != expected:
            self.error(
                path,
                line,
                f"{action} must use peeled commit {expected}, got {revision}",
            )
        if action == "pre-commit/action":
            self.error(
                path,
                line,
                "pre-commit/action is forbidden: install the pinned pre-commit package directly",
            )
        return action

    def action_inputs(self, path: Path, step: MappingNode, action: str) -> None:
        inputs = self.mapping_value(step, "with")
        for name, (expected, required) in ACTION_INPUT_POLICY.get(action, {}).items():
            value = self.mapping_value(inputs, name)
            if value is None:
                if required:
                    self.error(
                        path,
                        step.start_mark.line + 1,
                        f"{action} must set {name}: {expected}",
                    )
                continue
            raw = self.scalar(value)
            if raw is None or raw.strip() != expected:
                self.error(
                    path,
                    value.start_mark.line + 1,
                    f"{action} input {name} must keep its fail-closed value "
                    f"{expected!r}, got {raw!r}",
                )

    def exact_toolchain(self, path: Path, key: ScalarNode, value: Node) -> None:
        line = key.start_mark.line + 1
        raw = self.scalar(value)
        if raw is None:
            self.error(path, line, f"{key.value} must be a scalar exact Rust release")
        elif not TOOLCHAIN_RE.fullmatch(raw.strip()):
            self.error(
                path, line, f"{key.value} must be an exact Rust release: {raw!r}"
            )

    def toolchain_input(self, path: Path, key: ScalarNode, value: Node) -> None:
        if isinstance(value, SequenceNode):
            for item in value.value:
                self.toolchain_input(path, key, item)
            return
        line = key.start_mark.line + 1
        raw = self.scalar(value)
        if raw is None:
            self.error(
                path,
                line,
                "toolchain must be a scalar exact release or approved expression",
            )
        elif (
            raw.strip() not in APPROVED_TOOLCHAIN_EXPRESSIONS
            and not TOOLCHAIN_RE.fullmatch(raw.strip())
        ):
            self.error(
                path,
                line,
                f"toolchain must be exact or one of {sorted(APPROVED_TOOLCHAIN_EXPRESSIONS)}: {raw!r}",
            )

    def python_input(self, path: Path, key: ScalarNode, value: Node) -> None:
        line = key.start_mark.line + 1
        raw = self.scalar(value)
        if raw is None:
            self.error(
                path, line, "python-version must be a scalar exact patch release"
            )
        elif raw.strip() not in APPROVED_PYTHON_EXPRESSIONS and not PYTHON_RE.fullmatch(
            raw.strip()
        ):
            self.error(
                path,
                line,
                f"python-version must be exact or {sorted(APPROVED_PYTHON_EXPRESSIONS)}: {raw!r}",
            )

    def cargo_commands(self, path: Path, line: int, value: str) -> None:
        # A run scalar may contain several shell commands. Stop at shell
        # separators so a later --locked cannot bless an earlier command. Tokenize
        # each segment so quoted text such as ``echo 'cargo test'`` is not treated
        # as an invocation, while global Cargo flags (including ``--locked``)
        # before the subcommand remain visible to the check.
        #
        # This is intentionally a small shell lexer, not a shell interpreter. A
        # regular-expression-only check cannot see Cargo hidden behind command
        # substitutions, eval, arrays, process substitutions, or a continued
        # line. Those constructs are either rejected or admitted only for the
        # reviewed, literal forms used by the repository's runners.
        value = re.sub(r"\\(?:\r\n|\n)", " ", value)
        global_options_with_values = {"--color", "--config", "-C"}

        def strip_shell_comment(text: str) -> str:
            quote: str | None = None
            escaped = False
            for index, char in enumerate(text):
                if quote == "'":
                    if char == "'":
                        quote = None
                    continue
                if quote == '"':
                    if escaped:
                        escaped = False
                    elif char == "\\":
                        escaped = True
                    elif char == '"':
                        quote = None
                    continue
                if char in {"'", '"'}:
                    quote = char
                elif char == "#" and (
                    index == 0
                    or text[index - 1].isspace()
                    or text[index - 1] in ";|&()"
                ):
                    return text[:index]
            return text

        reviewed_argument_variables = {
            "pkg",
            "target",
            "name",
            "BLR_PACKAGE_ARGS",
            "LIB_PACKAGE_NAME",
        }
        # These are the only executable expansions admitted by the reviewed
        # package runner. `prefix` is an argv array assembled from the
        # selected Cargo path; `CARGO_BIN` is populated by `type -P cargo`.
        reviewed_command_variables = {"prefix", "CARGO_BIN"}

        def shell_segments(script: str) -> list[tuple[int, str]]:
            """Split top-level shell commands while retaining substitutions."""

            segments: list[tuple[int, str]] = []
            start = 0
            line_offset = 0
            quote: str | None = None
            escaped = False
            substitution_depth = 0
            index = 0
            while index < len(script):
                char = script[index]
                if escaped:
                    escaped = False
                    index += 1
                    continue
                if char == "\\":
                    escaped = True
                    index += 1
                    continue
                if quote == "'":
                    if char == "'":
                        quote = None
                    index += 1
                    continue
                if quote == '"':
                    if script.startswith("$(", index):
                        substitution_depth += 1
                        index += 2
                        continue
                    if substitution_depth and char == ")":
                        substitution_depth -= 1
                        index += 1
                        continue
                    if char == '"':
                        quote = None
                    index += 1
                    continue
                if char in {"'", '"'}:
                    quote = char
                    index += 1
                    continue
                if (
                    script.startswith("$(", index)
                    or script.startswith("<(", index)
                    or script.startswith(">(", index)
                ):
                    substitution_depth += 1
                    index += 2
                    continue
                if substitution_depth and char == ")":
                    substitution_depth -= 1
                    index += 1
                    continue
                if substitution_depth == 0 and (char == "\n" or char in ";|&"):
                    segments.append((line_offset, script[start:index]))
                    line_offset += script[start : index + 1].count("\n")
                    start = index + 1
                index += 1
            segments.append((line_offset, script[start:]))
            return segments

        def matching_substitution(text: str, start: int) -> int:
            """Return the end of a ``$(...)``/``<(...)`` region, or len(text)."""

            depth = 1
            quote: str | None = None
            escaped = False
            index = start + 2
            while index < len(text):
                char = text[index]
                if escaped:
                    escaped = False
                    index += 1
                    continue
                if char == "\\":
                    escaped = True
                    index += 1
                    continue
                if quote == "'":
                    if char == "'":
                        quote = None
                    index += 1
                    continue
                if quote == '"':
                    if char == "\\":
                        escaped = True
                    elif char == '"':
                        quote = None
                    index += 1
                    continue
                if char in {"'", '"'}:
                    quote = char
                    index += 1
                    continue
                if (
                    text.startswith("$(", index)
                    or text.startswith("<(", index)
                    or text.startswith(">(", index)
                ):
                    depth += 1
                    index += 2
                    continue
                if char == ")":
                    depth -= 1
                    if depth == 0:
                        return index + 1
                index += 1
            return len(text)

        def dynamic_spans(text: str) -> list[tuple[str, str]]:
            """Find active shell dynamic constructs and their source text."""

            spans: list[tuple[str, str]] = []
            quote: str | None = None
            escaped = False
            index = 0
            while index < len(text):
                char = text[index]
                if escaped:
                    escaped = False
                    index += 1
                    continue
                if char == "\\":
                    escaped = True
                    index += 1
                    continue
                if quote == "'":
                    if char == "'":
                        quote = None
                    index += 1
                    continue
                if quote == '"':
                    if char == "\\":
                        escaped = True
                    elif char == '"':
                        quote = None
                    elif text.startswith("$(", index):
                        end = matching_substitution(text, index)
                        spans.append(("command substitution", text[index:end]))
                        index = end
                        continue
                    elif char == "`":
                        end = index + 1
                        while end < len(text):
                            if text[end] == "`" and text[end - 1] != "\\":
                                end += 1
                                break
                            end += 1
                        spans.append(("backtick substitution", text[index:end]))
                        index = end
                        continue
                    elif char == "$":
                        if index + 1 < len(text) and text[index + 1] == "{":
                            end = index + 2
                            depth = 1
                            while end < len(text) and depth:
                                if text[end] == "{":
                                    depth += 1
                                elif text[end] == "}":
                                    depth -= 1
                                end += 1
                            spans.append(("parameter expansion", text[index:end]))
                            index = end
                            continue
                        match = re.match(
                            r"\$[A-Za-z_][A-Za-z0-9_]*|\$[@*#?$!-]", text[index:]
                        )
                        if match:
                            spans.append(("parameter expansion", match.group(0)))
                            index += len(match.group(0))
                            continue
                    index += 1
                    continue
                if char in {"'", '"'}:
                    quote = char
                    index += 1
                    continue
                if text.startswith("$(", index):
                    end = matching_substitution(text, index)
                    spans.append(("command substitution", text[index:end]))
                    index = end
                    continue
                if text.startswith("<(", index) or text.startswith(">(", index):
                    end = matching_substitution(text, index)
                    spans.append(("process substitution", text[index:end]))
                    index = end
                    continue
                if char == "`":
                    end = index + 1
                    while end < len(text):
                        if text[end] == "`" and text[end - 1] != "\\":
                            end += 1
                            break
                        end += 1
                    spans.append(("backtick substitution", text[index:end]))
                    index = end
                    continue
                if char == "$":
                    if index + 1 < len(text) and text[index + 1] == "{":
                        end = index + 2
                        depth = 1
                        while end < len(text) and depth:
                            if text[end] == "{":
                                depth += 1
                            elif text[end] == "}":
                                depth -= 1
                            end += 1
                        spans.append(("parameter expansion", text[index:end]))
                        index = end
                        continue
                    match = re.match(
                        r"\$[A-Za-z_][A-Za-z0-9_]*|\$[@*#?$!-]", text[index:]
                    )
                    if match:
                        spans.append(("parameter expansion", match.group(0)))
                        index += len(match.group(0))
                        continue
                index += 1
            return spans

        def expansion_name(raw: str) -> tuple[str | None, bool]:
            match = re.fullmatch(
                r"\$\{([A-Za-z_][A-Za-z0-9_]*)([^}]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)", raw
            )
            if match is None:
                return None, False
            name = match.group(1) or match.group(3)
            suffix = match.group(2) or ""
            # Operators/defaults are not reviewed; only a plain variable or a
            # reviewed array expansion can be admitted as a Cargo argument.
            plain = not suffix or suffix in {"[@]", "[*]"}
            return name, plain

        def cargo_invocations(
            tokens: list[str],
        ) -> list[tuple[int, str, list[str], bool]]:
            invocations: list[tuple[int, str, list[str], bool]] = []
            for cargo_index, token in enumerate(tokens):
                if token != "cargo" and not token.endswith("/cargo"):
                    continue
                path_qualified = token.endswith("/cargo") and token != "cargo"
                index = cargo_index + 1
                if index < len(tokens) and tokens[index].startswith("+"):
                    index += 1
                while index < len(tokens):
                    option = tokens[index]
                    if option in global_options_with_values:
                        index += 2
                    elif option.startswith("-"):
                        index += 1
                    else:
                        break
                if index < len(tokens):
                    invocations.append(
                        (
                            cargo_index,
                            tokens[index],
                            tokens[cargo_index + 1 :],
                            path_qualified,
                        )
                    )
            return invocations

        def cargo_lock_before_passthrough(cargo_args: list[str]) -> bool:
            """`--locked` after Cargo's `--` belongs to the child command."""

            try:
                passthrough = cargo_args.index("--")
            except ValueError:
                passthrough = len(cargo_args)
            return "--locked" in cargo_args[:passthrough]

        def cargo_text_is_locked(text: str) -> bool:
            try:
                tokens = shlex.split(
                    strip_shell_comment(text), comments=False, posix=True
                )
            except ValueError:
                return False
            return any(
                cargo_lock_before_passthrough(args)
                for _, _, args, _ in cargo_invocations(tokens)
            )

        def resolver_is_locked(name: str, cargo_args: list[str]) -> bool:
            if name == "llvm-cov" and cargo_args[1:2] == ["clean"]:
                return (
                    not cargo_lock_before_passthrough(cargo_args)
                    and "--workspace" in cargo_args[2:]
                )
            return cargo_lock_before_passthrough(cargo_args)

        def reviewed_substitution(body: str) -> bool:
            for kind, raw in dynamic_spans(body):
                if kind != "parameter expansion":
                    return False
                name, plain = expansion_name(raw)
                if name not in reviewed_argument_variables or not plain:
                    return False
            try:
                body_tokens = shlex.split(
                    strip_shell_comment(body), comments=False, posix=True
                )
            except ValueError:
                return False
            invocations = cargo_invocations(body_tokens)
            if not invocations:
                # package_gate.sh resolves the selected Cargo executable with
                # ``type -P cargo``. That is a reviewed lookup, not an
                # invocation; no other command substitution containing Cargo is
                # admitted without a direct, locked Cargo command.
                return bool(
                    re.fullmatch(
                        r"(?:type|command)\s+-(?:P|v)\s+['\"]?cargo['\"]?",
                        strip_shell_comment(body).strip(),
                    )
                )
            if len(invocations) != 1:
                return False
            _, name, args, path_qualified = invocations[0]
            if path_qualified or name not in RESOLVER_CARGO_COMMANDS:
                return False
            return resolver_is_locked(name, args)

        def preflight_dynamic_segment(segment: str, offset: int) -> None:
            clean = strip_shell_comment(segment).strip()
            if not clean:
                return
            spans = dynamic_spans(clean)
            dynamic_parameter_names: list[tuple[str, bool]] = []
            cargo_word = re.search(r"(?<![A-Za-z0-9_-])cargo(?![A-Za-z0-9_-])", clean)
            span_cursor = 0

            def substitution_is_command_position(prefix: str) -> bool:
                prefix = prefix.strip()
                if not prefix:
                    return True
                assignment = r"[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|[^\s]+)"
                if re.fullmatch(rf"(?:{assignment}\s*)+", prefix):
                    return True
                if re.fullmatch(
                    rf"(?:env|command|exec|builtin)(?:\s+|$)(?:{assignment}\s*)*",
                    prefix,
                ):
                    return True
                return bool(re.fullmatch(r"(?:if|then|while|until|do|!)\s*", prefix))

            for kind, raw in spans:
                span_start = clean.find(raw, span_cursor)
                if span_start < 0:
                    span_start = span_cursor
                span_cursor = span_start + len(raw)
                if kind == "parameter expansion":
                    name, plain = expansion_name(raw)
                    if name is None:
                        if cargo_word is not None:
                            self.error(
                                path,
                                line + offset,
                                "unreviewed shell parameter expansion near Cargo",
                            )
                    elif cargo_word is None or clean.find(raw) > cargo_word.start():
                        dynamic_parameter_names.append((name, plain))
                    continue
                body = raw[2:-1] if raw.startswith(("$(", "<(", ">(")) else raw[1:-1]
                body_has_cargo = re.search(
                    r"(?<![A-Za-z0-9_-])cargo(?![A-Za-z0-9_-])", body
                )
                if not body_has_cargo:
                    continue
                if kind == "command substitution" and substitution_is_command_position(
                    clean[:span_start]
                ):
                    self.error(
                        path,
                        line + offset,
                        "Cargo executable cannot be selected by a command substitution",
                    )
                nested = any(
                    nested_kind != "parameter expansion"
                    for nested_kind, _ in dynamic_spans(body)
                )
                if (
                    kind != "command substitution"
                    or nested
                    or re.search(r"\bprintf\b", body)
                    or not reviewed_substitution(body)
                ):
                    self.error(
                        path,
                        line + offset,
                        f"Cargo in {kind} is not a reviewed static invocation",
                    )

            try:
                tokens = shlex.split(clean, comments=False, posix=True)
            except ValueError:
                tokens = []
            invocations = cargo_invocations(tokens)
            resolver_invocations = [
                invocation
                for invocation in invocations
                if invocation[1] in RESOLVER_CARGO_COMMANDS
            ]
            # Do not let an expansion splice itself into the executable word
            # (``cargo${IFS}test``) or otherwise change the Cargo tokenization
            # after this lexer has inspected it.
            if re.search(
                r"(?<![A-Za-z0-9_-])cargo(?=(?:\$|`|<\(|>\())",
                clean,
            ) or re.search(
                r"(?:\$\{[^}\n]*\}|\$[A-Za-z_][A-Za-z0-9_]*|`[^`]*`|\$\([^)]*\)|<\([^)]*\)|>\([^)]*\))cargo(?![A-Za-z0-9_-])",
                clean,
            ):
                self.error(
                    path,
                    line + offset,
                    "Cargo executable cannot be adjacent to a shell expansion",
                )
            if resolver_invocations:
                # A substitution attached to a resolver command is a dynamic
                # argument even when its body does not spell ``cargo``. The
                # command's lock flag cannot make data-producing shell code
                # reviewable. Direct substitutions containing one reviewed,
                # locked Cargo command remain allowed when no outer resolver
                # command is present (for example, the live runner captures
                # ``$(cargo test --locked ...)``).
                for kind, _ in spans:
                    if kind in {
                        "command substitution",
                        "process substitution",
                        "backtick substitution",
                    }:
                        self.error(
                            path,
                            line + offset,
                            f"dynamic {kind} attached to resolver-backed Cargo is not reviewed",
                        )
            array_assignment = re.search(
                r"(?:^|[;&|\s])(?:[A-Za-z_][A-Za-z0-9_]*\s*=\s*)\((?P<body>[^)]*)\)",
                clean,
            )
            if array_assignment and re.search(
                r"(?<![A-Za-z0-9_-])cargo(?![A-Za-z0-9_-])",
                array_assignment.group("body"),
            ):
                self.error(
                    path,
                    line + offset,
                    "Cargo executable or resolver cannot be constructed through a shell array",
                )
            if any("[" in raw and "]" in raw for _, raw in spans) and invocations:
                for name, _ in dynamic_parameter_names:
                    if name not in reviewed_argument_variables:
                        self.error(
                            path,
                            line + offset,
                            f"dynamic Cargo argument expansion {name!r} is not reviewed",
                        )
            for _, name, args, path_qualified in invocations:
                if path_qualified:
                    self.error(
                        path,
                        line + offset,
                        "path-qualified cargo executable is not an approved tool identity",
                    )
                if name.startswith(("$", "$(", "`")) or "[" in name:
                    self.error(
                        path,
                        line + offset,
                        "dynamic Cargo subcommand is not reviewed",
                    )
                if name not in RESOLVER_CARGO_COMMANDS:
                    continue
                if any(
                    name not in reviewed_argument_variables or not plain
                    for name, plain in dynamic_parameter_names
                ):
                    self.error(
                        path,
                        line + offset,
                        f"dynamic arguments for cargo {name} are not reviewed",
                    )
                # A direct Cargo command embedded in an array or substitution is
                # dynamic even when it carries a literal lock flag. The reviewed
                # runner exception is handled only for a single direct command
                # substitution above.

            # ``printf 'cargo test' | bash`` and its equivalent with a shell
            # wrapper are command construction, even though shlex correctly
            # treats the quoted text as one argument. No lock flag can make
            # generated shell source reviewable.
            if re.search(r"(?:^|[;&|\s])printf(?:\s|$)", clean) and re.search(
                r"(?<![A-Za-z0-9_-])cargo(?![A-Za-z0-9_-])", clean
            ):
                self.error(
                    path,
                    line + offset,
                    "printf-generated Cargo command is not reviewed",
                )

            dynamic_command = re.compile(
                r"(?<![\w$])['\"]?\$(?:\{(?P<variable>[A-Za-z_][A-Za-z0-9_]*)(?:[^}\n]*)\}|(?P<plain_variable>[A-Za-z_][A-Za-z0-9_]*))['\"]?\s+"
                r"(?:(?:--[^\s;&|]+|-[^\s;&|]+|\+[^\s;&|]+)\s+)*(?P<name>[A-Za-z][A-Za-z0-9_-]*)"
            )

            def dynamic_command_position(prefix: str) -> bool:
                prefix = prefix.strip()
                if not prefix:
                    return True
                assignment = r"[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|[^\s]+)"
                return bool(
                    re.fullmatch(rf"(?:{assignment}\s*)+", prefix)
                    or re.fullmatch(
                        rf"(?:env(?:\s+|$))?(?:{assignment}\s*)*(?:(?:command|exec|builtin)(?:\s+|$))?(?:{assignment}\s*)*",
                        prefix,
                    )
                    or re.fullmatch(r"(?:if|then|while|until|do|!)\s*", prefix)
                )

            for match in dynamic_command.finditer(clean):
                prefix = clean[: match.start()].rstrip().rstrip("'\"")
                if (
                    dynamic_command_position(prefix)
                    and match.group("name") in RESOLVER_CARGO_COMMANDS
                    and (match.group("variable") or match.group("plain_variable"))
                    not in reviewed_command_variables
                ):
                    self.error(
                        path,
                        line + offset,
                        f"dynamic Cargo command {match.group('name')} is not reviewed",
                    )

            # eval and shell -c execute data as a second shell program. There is
            # no sound way to prove that an expansion cannot select Cargo, so the
            # command is rejected even when a visible --locked appears.
            if re.search(r"(?:^|[;&|\s])eval(?:\s|$)", clean):
                self.error(
                    path,
                    line + offset,
                    "eval is forbidden around resolver-backed Cargo",
                )
            if re.search(
                r"(?:^|[;&|\s])(?:[^;&|\s]*/)?(?:bash|dash|sh|zsh)"
                r"(?:\s+[^;&|]*)?\s(?:-[^-;&|]*c|--command)(?:\s|$)",
                clean,
            ):
                self.error(
                    path, line + offset, "opaque shell -c execution is not reviewed"
                )
            # Inline-program options are short clusters (``-c``, ``-Ic``, ``-ne``) or the
            # spelled-out ``--command``/``--eval``. Other long options, such as Cargo's
            # ``--verbose`` after the ``python`` feature name, carry no program text.
            if re.search(
                r"(?<![A-Za-z0-9_-])(?:[^;&|\s]*/)?(?:python3?|perl|ruby)"
                r"(?:\s+[^;&|]*)*\s+"
                r"(?:-(?!-)[^\s;&|]*[ce]|--(?:command|eval))(?=\s|$)",
                clean,
            ):
                self.error(
                    path,
                    line + offset,
                    "opaque interpreter payload is not reviewed",
                )

        # A shell can hide a second program behind a pipeline even when the
        # generated text contains a visible `--locked` flag. There is no
        # reviewable Cargo invocation in `echo 'cargo test' | bash`, so reject
        # every top-level pipeline whose consumer is a shell interpreter.
        opaque_shell_pipeline = re.compile(
            r"(?im)(?:^|[;&\n])\s*[^;&\n|]+\|\s*"
            r"(?:(?:/?[A-Za-z0-9_.-]+/)*)(?:bash|dash|sh|zsh|python3?|perl|ruby)(?=\s|$)"
        )
        for pipeline in opaque_shell_pipeline.finditer(value):
            self.error(
                path,
                line + value[: pipeline.start()].count("\n"),
                "opaque shell pipeline is not reviewed",
            )

        # A variable containing complete shell source is an executable, not a
        # reviewed Cargo argument. Reject it when expanded as the command word,
        # including quoted forms such as `x="cargo test"; "$x"`. The two
        # reviewed executable variables are retained for package_gate.sh; a
        # direct literal assignment to either variable is not trusted.
        literal_command_variables: set[str] = set()
        literal_command_assignment = re.compile(
            r"""(?:^|[;&|\n])\s*(?:export\s+)?
                (?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*=\s*
                (?P<value>
                    "(?:[^"\\\n]|\\.)*\bcargo\b(?:[^"\\\n]|\\.)*"
                    |'(?:[^'\n]|'')*\bcargo\b(?:[^'\n]|'')*'
                    |cargo(?=\s*(?:[;&|\n]|$))
                )""",
            re.VERBOSE,
        )
        for assignment in literal_command_assignment.finditer(value):
            assigned = assignment.group("value")
            # `CARGO_BIN="$(type -P cargo)"` is the reviewed executable
            # lookup used by package_gate.sh, not literal shell source.
            if "$(" not in assigned and "`" not in assigned and "$" not in assigned:
                literal_command_variables.add(assignment.group("name"))

        command_expansion = re.compile(
            r"""^(?:(?:[A-Za-z_][A-Za-z0-9_]*=
                    (?:'[^']*'|"[^"]*"|[^"'\s;&|]+))\s*)*
                (?:(?:env|command|exec|builtin)\s+)?
                ["']?\$\{
                    (?P<braced>[A-Za-z_][A-Za-z0-9_]*)(?P<suffix>[^}\n]*)
                \}["']?
                (?=\s|$)
                |
                ^(?:(?:[A-Za-z_][A-Za-z0-9_]*=
                    (?:'[^']*'|"[^"]*"|[^"'\s;&|]+))\s*)*
                (?:(?:env|command|exec|builtin)\s+)?
                ["']?\$(?P<plain>[A-Za-z_][A-Za-z0-9_]*)["']?
                (?=\s|$)""",
            re.VERBOSE,
        )

        for offset, segment in shell_segments(value):
            preflight_dynamic_segment(segment, offset)
            clean = strip_shell_comment(segment).strip()
            # `shell_segments` intentionally splits `&&` and `||` so each
            # command is checked independently. A test fragment after that
            # split can begin with a quoted parameter expansion; it is a
            # condition operand, not an executable word.
            if re.search(
                r"(?:^|\s)(?:==|!=|=~|-eq|-ne|-lt|-le|-gt|-ge)(?:\s|$)",
                clean,
            ):
                continue
            # Do not treat parameter expansions nested inside a command
            # substitution as the outer command word. `shell_segments` keeps
            # substitutions intact so the dedicated dynamic-span checks can
            # inspect them as a unit.
            if "$(" in clean or "`" in clean:
                continue
            expansion = command_expansion.match(clean)
            if expansion is None:
                continue
            name = expansion.group("braced") or expansion.group("plain")
            suffix = expansion.group("suffix") or ""
            if (
                name not in reviewed_command_variables
                or name in literal_command_variables
                or suffix not in {"", "[@]", "[*]"}
            ):
                self.error(
                    path,
                    line + offset,
                    "dynamic shell expansion cannot select a Cargo executable",
                )

        def allows_unlocked(name: str, cargo_args: list[str]) -> bool:
            return name in ALLOWED_CARGO_COMMANDS_WITHOUT_LOCK or (
                name == "llvm-cov"
                and cargo_args[1:2] == ["clean"]
                and "--workspace" in cargo_args[2:]
            )

        fallback_pattern = re.compile(
            r"\bcargo(?:\s+\+[^\s;&|]+)?(?:\s+--[^\s;&|]+)*\s+"
            r"(?P<name>[A-Za-z0-9][A-Za-z0-9_-]*)(?P<tail>[^\n;&|]*)"
        )
        opaque_cargo_pattern = re.compile(
            r"""\$\(\s*(?:[A-Za-z0-9_./-]+/)?cargo(?:\s|\))"""
            r"""|\x60\s*(?:[A-Za-z0-9_./-]+/)?cargo(?:\s|\x60)"""
            r"""|\b(?:bash|dash|sh|zsh)\b[^;&|]*\s"""
            r"""(?:-[^-;&|]*c|--command)\s+['"]\s*"""
            r"""(?:[A-Za-z0-9_./-]+/)?cargo(?:\s|['"])"""
        )

        def opaque_policy_texts(text: str) -> list[str]:
            pieces: list[str] = []
            for match in re.finditer(
                r"""(?:-[^-;&|]*c|--command)\s+(['"])(?P<script>.*?)\1""",
                text,
            ):
                pieces.append(strip_shell_comment(match.group("script")))
            for match in re.finditer(r"\$\((?P<script>[^()]*)\)", text):
                pieces.append(strip_shell_comment(match.group("script")))
            for match in re.finditer(r"`(?P<script>[^`]*)`", text):
                pieces.append(strip_shell_comment(match.group("script")))
            return pieces or [strip_shell_comment(text)]

        # Shell variables and aliases can hide the executable from shlex's
        # literal ``cargo`` check. Resolve known Cargo-named or locally assigned
        # variables; an unrecognized shell expansion is left to the surrounding
        # command checks to avoid treating ordinary message text as Cargo.
        cargo_option_prefix = r"""(?:(?:--(?:color|config)|-C)(?:\s+[^\s;&|]+)?|\+[^\s;&|]+|--[^\s;&|]+|-[^\s;&|]+)\s+"""
        dynamic_command_pattern = re.compile(
            r"""(?<![\w$])['"]?\$(?:
                \{!? (?P<braced>[A-Za-z_][A-Za-z0-9_]*)(?:[^}\n]*)\}
                |(?P<plain>[A-Za-z_][A-Za-z0-9_]*)
            )['"]?\s+
            (?P<options>(?:"""
            + cargo_option_prefix
            + r""" )*)
            (?P<name>[A-Za-z][A-Za-z0-9_-]*)(?P<tail>[^\n;&|]*)""",
            re.VERBOSE,
        )
        alias_command_pattern = re.compile(
            r"""(?<![\w$])(?P<alias>[A-Za-z_][A-Za-z0-9_]*)\s+
                (?P<options>(?:"""
            + cargo_option_prefix
            + r""" )*)
                (?P<name>[A-Za-z][A-Za-z0-9_-]*)(?P<tail>[^\n;&|]*)""",
            re.VERBOSE,
        )
        alias_assignment_pattern = re.compile(
            r"""(?:^|[;&|\s])(?:export\s+)?
                (?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*=\s*
                ['"]?cargo['"]?(?=\s|[;&|\n]|$)""",
            re.VERBOSE,
        )
        alias_definition_pattern = re.compile(
            r"""(?:^|[;&|\s])alias\s+
                (?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*=\s*
                ['"]?cargo['"]?(?=\s|[;&|\n]|$)""",
            re.VERBOSE,
        )
        assignment_pattern = re.compile(
            r"""(?:^|[;&|\s])(?:export\s+)?
                (?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*=\s*
                (?P<value>[^;&|\n]+)""",
            re.VERBOSE,
        )
        function_pattern = re.compile(
            r"""(?:function\s+)?(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*
                (?:\(\s*\))?\s*\{(?P<body>[^}]*)\}""",
            re.VERBOSE | re.DOTALL,
        )
        alias_vars: set[str] = set()
        alias_vars.update(
            match.group("name")
            for match in function_pattern.finditer(value)
            if re.search(r"\bcargo\b", match.group("body"))
        )
        for shell_line in value.splitlines():
            if shell_line.lstrip().startswith("#"):
                continue
            alias_vars.update(
                match.group("name")
                for match in alias_assignment_pattern.finditer(shell_line)
            )
            alias_vars.update(
                match.group("name")
                for match in alias_definition_pattern.finditer(shell_line)
            )
            for match in assignment_pattern.finditer(shell_line):
                if match.group("name").upper().startswith("CARGO") or re.search(
                    r"\bcargo\b", match.group("value"), re.IGNORECASE
                ):
                    alias_vars.add(match.group("name"))

        def check_dynamic_command(
            name: str,
            options: str,
            tail: str,
            command_kind: str,
            offset: int,
        ) -> None:
            if name in ALLOWED_CARGO_COMMANDS_WITHOUT_LOCK:
                return
            command_text = strip_shell_comment(f"{options}{name}{tail}")
            try:
                tail_args = shlex.split(
                    strip_shell_comment(tail), comments=False, posix=True
                )
            except ValueError:
                tail_args = tail.split()
            dynamic_args = [
                name,
                *[token.rstrip(")]}'\"`") for token in tail_args],
            ]
            if not dynamic_args:
                return
            if name not in RESOLVER_CARGO_COMMANDS:
                return
            if name == "llvm-cov" and dynamic_args[1:2] == ["clean"]:
                if (
                    cargo_text_is_locked(f"cargo {command_text}")
                    or "--workspace" not in dynamic_args[2:]
                ):
                    self.error(
                        path,
                        line + offset,
                        "cargo llvm-cov clean must be exactly workspace-scoped and unlocked",
                    )
                return
            if cargo_text_is_locked(f"cargo {command_text}"):
                return
            self.error(
                path,
                line + offset,
                f"dynamic Cargo {command_kind} {name} command lacks --locked",
            )

        def dynamic_is_command_position(segment: str, match: re.Match[str]) -> bool:
            prefix = segment[: match.start()].strip()
            if not prefix:
                return True
            assignment = r"[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|\"[^\"]*\"|[^\s]+)"
            if re.fullmatch(rf"(?:{assignment}\s*)+", prefix):
                return True
            if re.fullmatch(
                rf"(?:env|command|exec|builtin)\s+(?:{assignment}\s*)*", prefix
            ):
                return True
            if re.fullmatch(r"(?:if|then|while|until|do|!)\s*", prefix):
                return True
            if re.search(r"\b(?:eval)\s+[\"']?$", prefix):
                return True
            if re.search(
                r"\b(?:bash|dash|sh|zsh)\b.*\s(?:-[^-;&|]*c|--command)\s+[\"']?$",
                prefix,
            ):
                return True
            if re.search(
                r"\b(?:bash|dash|sh|zsh)\b.*(?:-[^-;&|]*c|--command)\s*$",
                prefix,
            ):
                return True
            if prefix.rfind("$(") > prefix.rfind(")"):
                return True
            return prefix.count("`") % 2 == 1

        for offset, raw_segment in shell_segments(value):
            if raw_segment.lstrip().startswith("#"):
                continue
            segment = strip_shell_comment(raw_segment)
            # One iteration keeps the legacy token checks scoped to this
            # segment while the top-level splitter now handles shell nesting.
            for _ in (None,):
                dynamic_match = dynamic_command_pattern.search(segment)
                alias_match = alias_command_pattern.search(segment)
                known_alias_match = (
                    alias_match is not None and alias_match.group("alias") in alias_vars
                )
                if (
                    not re.search(r"\bcargo\b", segment)
                    and dynamic_match is None
                    and not known_alias_match
                ):
                    continue
                if dynamic_match is not None:
                    variable_name = dynamic_match.group(
                        "braced"
                    ) or dynamic_match.group("plain")
                    if (
                        variable_name in alias_vars
                        or variable_name.upper().startswith("CARGO")
                        or dynamic_is_command_position(segment, dynamic_match)
                    ):
                        check_dynamic_command(
                            dynamic_match.group("name"),
                            dynamic_match.group("options") or "",
                            dynamic_match.group("tail"),
                            "variable",
                            offset,
                        )
                if known_alias_match and alias_match is not None:
                    check_dynamic_command(
                        alias_match.group("name"),
                        alias_match.group("options") or "",
                        alias_match.group("tail"),
                        "alias",
                        offset,
                    )
                opaque_match = opaque_cargo_pattern.search(segment)
                if opaque_match is not None:
                    opaque_text = segment[opaque_match.start() :]
                    if any(
                        not cargo_text_is_locked(policy_text)
                        for policy_text in opaque_policy_texts(opaque_text)
                    ):
                        self.error(
                            path,
                            line + offset,
                            "Cargo command in a shell wrapper/substitution lacks --locked",
                        )
                    continue
                try:
                    tokens = shlex.split(segment, comments=False, posix=True)
                except ValueError:
                    # A command substitution can span a YAML block-scalar line,
                    # so tokenizing one line may see an intentionally continued
                    # quote. Retain a conservative lexical fallback for these
                    # cases; it still requires --locked on the complete match.
                    matches = list(fallback_pattern.finditer(segment))
                    if not matches:
                        self.error(
                            path, line + offset, "Cargo command cannot be tokenized"
                        )
                        continue
                    for match in matches:
                        if match.group("name") == "llvm-cov" and re.search(
                            r"\bllvm-cov\s+clean(?:\s|$)", match.group(0)
                        ):
                            words = match.group(0).split()
                            if (
                                cargo_lock_before_passthrough(words[1:])
                                or "--workspace" not in words
                            ):
                                self.error(
                                    path,
                                    line + offset,
                                    "cargo llvm-cov clean must be exactly workspace-scoped and unlocked",
                                )
                            continue
                        if match.group(
                            "name"
                        ) in RESOLVER_CARGO_COMMANDS and not cargo_lock_before_passthrough(
                            match.group(0).split()[1:]
                        ):
                            self.error(
                                path,
                                line + offset,
                                f"cargo {match.group('name')} command lacks --locked",
                            )
                    continue
                for cargo_index, token in enumerate(tokens):
                    if token != "cargo" and token.rsplit("/", 1)[-1] != "cargo":
                        continue
                    index = cargo_index + 1
                    if index < len(tokens) and tokens[index].startswith("+"):
                        index += 1
                    while index < len(tokens):
                        option = tokens[index]
                        if option in global_options_with_values:
                            index += 2
                        elif option.startswith("-"):
                            index += 1
                        else:
                            break
                    if index >= len(tokens):
                        continue
                    name = tokens[index]
                    cargo_args = tokens[cargo_index + 1 :]
                    if name.startswith(("$", "$(", "`")) or "[" in name:
                        self.error(
                            path,
                            line + offset,
                            "dynamic Cargo subcommand is not reviewed",
                        )
                    if name not in RESOLVER_CARGO_COMMANDS:
                        continue
                    if name == "llvm-cov" and cargo_args[1:2] == ["clean"]:
                        if (
                            cargo_lock_before_passthrough(cargo_args)
                            or "--workspace" not in cargo_args[2:]
                        ):
                            self.error(
                                path,
                                line + offset,
                                "cargo llvm-cov clean must be exactly workspace-scoped and unlocked",
                            )
                        continue
                    if cargo_lock_before_passthrough(cargo_args):
                        continue
                    if not allows_unlocked(name, cargo_args):
                        self.error(
                            path, line + offset, f"cargo {name} command lacks --locked"
                        )

    def walk_workflow(self, path: Path, text: str, node: Node) -> None:
        lines = text.splitlines()
        seen: set[int] = set()
        setup_python_steps: list[tuple[MappingNode, ScalarNode]] = []
        checkout_steps: list[tuple[MappingNode, ScalarNode]] = []

        def walk(current: Node) -> None:
            identity = id(current)
            if identity in seen:
                return
            seen.add(identity)
            if isinstance(current, MappingNode):
                for key, value in current.value:
                    if not isinstance(key, ScalarNode):
                        walk(key)
                        walk(value)
                        continue
                    name = key.value
                    if name == "uses":
                        action = self.action(path, lines, key, value)
                        if action is not None and isinstance(current, MappingNode):
                            self.action_inputs(path, current, action)
                        if action == "actions/setup-python" and isinstance(
                            current, MappingNode
                        ):
                            setup_python_steps.append((current, key))
                        elif action == "actions/checkout" and isinstance(
                            current, MappingNode
                        ):
                            checkout_steps.append((current, key))
                    elif name in {"MSRV", "STABLE_TOOLCHAIN", "BETA_TOOLCHAIN"}:
                        self.exact_toolchain(path, key, value)
                    elif name == "toolchain":
                        self.toolchain_input(path, key, value)
                    elif name == "PYTHON_VERSION":
                        line = key.start_mark.line + 1
                        raw = self.scalar(value)
                        if raw is None or not PYTHON_RE.fullmatch(raw.strip()):
                            self.error(
                                path,
                                line,
                                f"PYTHON_VERSION must be an exact patch release: {raw!r}",
                            )
                    elif name == "python-version":
                        self.python_input(path, key, value)
                    elif name == "run":
                        line = key.start_mark.line + 1
                        raw = self.scalar(value)
                        if raw is None:
                            self.error(path, line, "run must be a scalar shell script")
                        else:
                            self.cargo_commands(path, line, raw)
                    walk(key)
                    walk(value)
            elif isinstance(current, SequenceNode):
                for item in current.value:
                    walk(item)

        walk(node)

        for step, key in setup_python_steps:
            with_node = self.value_for(step, "with")
            version_node = self.value_for(with_node, "python-version")
            if version_node is None:
                self.error(
                    path,
                    key.start_mark.line + 1,
                    "actions/setup-python must set an exact python-version",
                )

        for step, key in checkout_steps:
            with_node = self.value_for(step, "with")
            persist_node = self.value_for(with_node, "persist-credentials")
            if self.scalar(persist_node) != "false":
                self.error(
                    path,
                    key.start_mark.line + 1,
                    "actions/checkout must set with.persist-credentials: false",
                )

    @staticmethod
    def mapping_value(node: Node | None, wanted: str) -> Node | None:
        for key, value in Policy.pairs(node):
            if isinstance(key, ScalarNode) and key.value == wanted:
                return value
        return None

    @staticmethod
    def scalar_values(node: Node | None) -> Iterable[str]:
        if isinstance(node, ScalarNode):
            yield node.value
        elif isinstance(node, MappingNode):
            for key, value in node.value:
                yield from Policy.scalar_values(key)
                yield from Policy.scalar_values(value)
        elif isinstance(node, SequenceNode):
            for item in node.value:
                yield from Policy.scalar_values(item)

    @staticmethod
    def workflow_triggers(node: Node) -> tuple[set[str], Node | None]:
        if not isinstance(node, MappingNode):
            return set(), None
        trigger_node = Policy.mapping_value(node, "on")
        if isinstance(trigger_node, MappingNode):
            triggers = {
                key.value
                for key, _ in trigger_node.value
                if isinstance(key, ScalarNode)
            }
        elif isinstance(trigger_node, SequenceNode):
            triggers = {
                item.value
                for item in trigger_node.value
                if isinstance(item, ScalarNode)
            }
        elif isinstance(trigger_node, ScalarNode):
            triggers = {trigger_node.value}
        else:
            triggers = set()
        return triggers, trigger_node

    @staticmethod
    def workflow_actions(node: Node | None) -> set[str]:
        """Return the repository/action part of every parsed ``uses`` value."""

        actions: set[str] = set()
        seen: set[int] = set()

        def walk(current: Node | None) -> None:
            if current is None:
                return
            identity = id(current)
            if identity in seen:
                return
            seen.add(identity)
            if isinstance(current, MappingNode):
                for key, value in current.value:
                    if Policy.scalar(key) == "uses":
                        raw = Policy.scalar(value)
                        if raw is not None:
                            actions.add(raw.rsplit("@", 1)[0])
                    walk(key)
                    walk(value)
            elif isinstance(current, SequenceNode):
                for item in current.value:
                    walk(item)

        walk(node)
        return actions

    @staticmethod
    def shell_executable_text(script: str) -> str:
        """Strip shell comments while preserving quoted ``#`` characters."""

        result: list[str] = []
        quote: str | None = None
        in_comment = False
        escaped = False
        for char in script:
            if in_comment:
                if char == "\n":
                    in_comment = False
                    result.append(char)
                continue
            if escaped:
                result.append(char)
                escaped = False
                continue
            if char == "\\" and quote != "'":
                result.append(char)
                escaped = True
                continue
            if quote is not None:
                result.append(char)
                if char == quote:
                    quote = None
                continue
            if char in {"'", '"'}:
                quote = char
                result.append(char)
            elif char == "#":
                result.append("\n")
                in_comment = True
            else:
                result.append(char)
        return "".join(result)

    def workflow_runner_policy(self, path: Path, workflow: Node) -> None:
        """Keep untrusted workflows on hosted runners and trusted jobs isolated.

        Every other protected workflow uses one of two exact repository/event/ref
        expressions, with X64 required for named daemon and wheel constraints.
        """

        jobs = self.mapping_value(workflow, "jobs")
        if not isinstance(jobs, MappingNode):
            return
        workflow_name = path.name
        if workflow_name == "release.yml":
            self.release_runner_policy(path, workflow, jobs)
            return
        for key, value in jobs.value:
            job_name = self.scalar(key) or "<unknown>"
            runner = self.mapping_value(value, "runs-on")
            line = key.start_mark.line + 1
            if workflow_name in RUNNER_POLICY_WORKFLOWS:
                advisory = workflow_name == "advisory.yml"
                approved = (
                    ADVISORY_RUNNER_EXPRESSIONS
                    if advisory
                    else TRUSTED_RUNNER_EXPRESSIONS
                )
                selector = self.scalar(runner)
                if selector not in approved:
                    self.error(
                        path,
                        line,
                        f"job {job_name!r} must use the exact trusted-hosted runner expression",
                    )
                elif (workflow_name, job_name) in X64_PINNED_JOBS and selector != (
                    ADVISORY_RUNNER if advisory else HOSTED_FALLBACK_RUNNER
                ):
                    self.error(
                        path,
                        line,
                        f"job {job_name!r} must use the X64 trusted-hosted runner expression",
                    )
            elif workflow_name == "pages.yml":
                continue
            else:
                self.hosted_runner_literal(path, line, job_name, runner)

        if workflow_name != "rust.yml":
            return

        seen_cache = False
        seen_nodes: set[int] = set()

        def walk(current: Node | None) -> None:
            nonlocal seen_cache
            if current is None:
                return
            identity = id(current)
            if identity in seen_nodes:
                return
            seen_nodes.add(identity)
            if isinstance(current, MappingNode):
                uses = self.scalar(self.mapping_value(current, "uses"))
                if uses is not None and uses.rsplit("@", 1)[0] == "Swatinem/rust-cache":
                    seen_cache = True
                    cache_if = self.scalar(self.mapping_value(current, "if"))
                    if cache_if != TRUSTED_RUNNER_CONDITION:
                        self.error(
                            path,
                            current.start_mark.line + 1,
                            "Rust cache must be restricted to the trusted private runner condition",
                        )
                for key, value in current.value:
                    walk(key)
                    walk(value)
            elif isinstance(current, SequenceNode):
                for item in current.value:
                    walk(item)

        walk(workflow)
        if not seen_cache:
            self.error(
                path, None, "rust.yml must keep its repository-pinned cache step"
            )

    def hosted_runner_literal(
        self, path: Path, line: int, job_name: str, runner: Node | None
    ) -> None:
        """Require one approved hosted-runner literal outside the named policies.

        Only an exact allowlisted scalar passes. Diagnostics name the most
        specific hazard; runner labels are case-insensitive, so the persistent
        and colliding labels are detected after case folding.
        """

        if self.scalar(runner) in APPROVED_HOSTED_RUNNERS:
            return
        approved = ", ".join(sorted(APPROVED_HOSTED_RUNNERS))
        if runner is None:
            self.error(
                path,
                line,
                f"job {job_name!r} must declare runs-on as an approved "
                f"hosted-runner literal ({approved})",
            )
            return
        value_text = " ".join(self.scalar_values(runner))
        folded = value_text.casefold()
        if "self-hosted" in folded:
            message = "introduces an unapproved persistent runner"
        elif "ubuntu-latest" in folded:
            message = "uses the colliding ubuntu-latest runner label"
        elif "${{" in value_text:
            message = (
                "selects its runner with an expression; use an approved "
                f"hosted-runner literal ({approved})"
            )
        elif not isinstance(runner, ScalarNode):
            message = (
                f"must select one approved hosted-runner literal ({approved}), "
                "not a label list or runner group"
            )
        else:
            message = (
                f"runner {value_text!r} is not an approved hosted-runner "
                f"literal ({approved})"
            )
        self.error(path, line, f"job {job_name!r} {message}")

    def release_runner_policy(
        self, path: Path, workflow: Node, jobs: MappingNode
    ) -> None:
        """Run candidate jobs on the X64 trusted selector behind exact private guards."""

        triggers, _ = self.workflow_triggers(workflow)
        if triggers != {"workflow_dispatch"}:
            self.error(
                path,
                None,
                "release runner split requires the guarded workflow_dispatch event",
            )

        job_nodes: dict[str, MappingNode] = {}
        for key, value in jobs.value:
            name = self.scalar(key)
            if name is None or not isinstance(value, MappingNode):
                self.error(
                    path,
                    key.start_mark.line + 1,
                    "release job names and definitions must be scalar/mapping pairs",
                )
                continue
            job_nodes[name] = value
        expected_jobs = RELEASE_GUARD_JOBS | RELEASE_CANDIDATE_JOBS
        if set(job_nodes) != expected_jobs:
            self.error(
                path,
                jobs.start_mark.line + 1,
                "release workflow must keep the exact guarded and candidate job set",
            )

        for name in sorted(RELEASE_GUARD_JOBS):
            job = job_nodes.get(name)
            if job is None:
                continue
            if (
                self.scalar(self.mapping_value(job, "runs-on"))
                not in TRUSTED_RUNNER_EXPRESSIONS
            ):
                self.error(
                    path,
                    job.start_mark.line + 1,
                    f"release guard job {name!r} must use the exact trusted-hosted runner expression",
                )

        def dependencies(job: MappingNode) -> set[str]:
            needs = self.mapping_value(job, "needs")
            if isinstance(needs, ScalarNode):
                return {needs.value}
            if isinstance(needs, SequenceNode):
                return {
                    item.value for item in needs.value if isinstance(item, ScalarNode)
                }
            return set()

        def ancestors(name: str, visited: set[str] | None = None) -> set[str]:
            visited = set() if visited is None else visited
            if name in visited:
                return set()
            visited.add(name)
            result = dependencies(job_nodes[name]) if name in job_nodes else set()
            for dependency in tuple(result):
                result.update(ancestors(dependency, visited))
            return result

        for name in sorted(RELEASE_CANDIDATE_JOBS):
            job = job_nodes.get(name)
            if job is None:
                continue
            if (
                self.scalar(self.mapping_value(job, "runs-on"))
                != RELEASE_CANDIDATE_RUNNER
            ):
                self.error(
                    path,
                    job.start_mark.line + 1,
                    f"release candidate job {name!r} must use the X64 trusted-hosted runner expression",
                )
            if not RELEASE_GUARD_JOBS <= ancestors(name):
                self.error(
                    path,
                    job.start_mark.line + 1,
                    f"release candidate job {name!r} must be downstream of both release guards",
                )

        actions = self.workflow_actions(workflow)
        for action in RELEASE_FORBIDDEN_ACTIONS:
            if action in actions:
                self.error(
                    path,
                    None,
                    f"release workflow must not use {action}; candidate jobs hand off "
                    "through scripts/release_retain.sh with digests in job outputs",
                )

    def pages_workflow_policy(
        self, path: Path, workflow: Node, actions: set[str]
    ) -> None:
        """Enforce the public, manually deployed rustdoc Pages workflow.

        This is selected by the canonical Pages filename or Pages actions, so a
        new workflow cannot evade the destination's trust boundary by being renamed.
        """

        triggers, trigger_node = self.workflow_triggers(workflow)
        if triggers != PAGES_TRIGGER_NAMES or not isinstance(trigger_node, MappingNode):
            self.error(
                path,
                None,
                "Pages workflow must allow exactly pull_request and workflow_dispatch",
            )

        expression_ref = re.compile(r"\$\{\{(?:(?!\}\}).)*\}\}", re.DOTALL)
        if any(
            re.search(r"\bsecrets\b", expression.group(0))
            for value in self.scalar_values(workflow)
            for expression in expression_ref.finditer(value)
        ):
            self.error(path, None, "Pages workflow must not reference secrets")

        permissions = self.mapping_value(workflow, "permissions")
        if not isinstance(permissions, MappingNode):
            self.error(
                path,
                None,
                "Pages workflow needs a mapped read-only top-level permissions policy",
            )
        else:
            entries: dict[str, str | None] = {}
            for key, value in permissions.value:
                name = self.scalar(key)
                if name is None:
                    self.error(
                        path, key.start_mark.line + 1, "permission name must be scalar"
                    )
                    continue
                entries[name] = self.scalar(value)
            if entries != {"contents": "read"}:
                self.error(
                    path,
                    permissions.start_mark.line + 1,
                    "Pages workflow top-level permissions must be exactly contents: read",
                )

        jobs = self.mapping_value(workflow, "jobs")
        if not isinstance(jobs, MappingNode):
            self.error(path, None, "Pages workflow needs mapped build and deploy jobs")
            return
        job_nodes: dict[str, MappingNode] = {}
        for key, value in jobs.value:
            name = self.scalar(key)
            if name is None or not isinstance(value, MappingNode):
                self.error(
                    path,
                    key.start_mark.line + 1,
                    "Pages job names and definitions must be scalar/mapping pairs",
                )
                continue
            job_nodes[name] = value
            if name not in PAGES_JOB_NAMES:
                self.error(path, key.start_mark.line + 1, f"unknown Pages job {name!r}")

            runner = self.scalar(self.mapping_value(value, "runs-on"))
            if runner != "ubuntu-24.04":
                self.error(
                    path,
                    value.start_mark.line + 1,
                    f"Pages job {name!r} must use hosted ubuntu-24.04",
                )

        for required in sorted(PAGES_JOB_NAMES):
            if required not in job_nodes:
                self.error(path, None, f"Pages workflow needs job {required!r}")
        build = job_nodes.get("build")
        deploy = job_nodes.get("deploy")
        if build is None or deploy is None:
            return

        def permission_entries(
            job: MappingNode, job_name: str
        ) -> dict[str, str | None] | None:
            node = self.mapping_value(job, "permissions")
            if not isinstance(node, MappingNode):
                self.error(
                    path,
                    job.start_mark.line + 1,
                    f"Pages {job_name} job needs a mapped permissions policy",
                )
                return None
            entries: dict[str, str | None] = {}
            for key, value in node.value:
                name = self.scalar(key)
                if name is None:
                    self.error(
                        path, key.start_mark.line + 1, "permission name must be scalar"
                    )
                    continue
                entries[name] = self.scalar(value)
            return entries

        build_permissions = self.mapping_value(build, "permissions")
        build_entries = permission_entries(build, "build")
        if build_entries != {"contents": "read"}:
            self.error(
                path,
                (
                    build_permissions.start_mark.line + 1
                    if build_permissions is not None
                    else build.start_mark.line + 1
                ),
                "Pages build permissions must be exactly contents: read",
            )
        deploy_entries = permission_entries(deploy, "deploy")
        if deploy_entries != {"pages": "write", "id-token": "write"}:
            node = self.mapping_value(deploy, "permissions")
            self.error(
                path,
                (
                    node.start_mark.line + 1
                    if node is not None
                    else deploy.start_mark.line + 1
                ),
                "Pages deploy permissions must be exactly pages/id-token: write",
            )

        needs = self.mapping_value(deploy, "needs")
        if isinstance(needs, ScalarNode):
            needs_names = {self.scalar(needs)}
        elif isinstance(needs, SequenceNode):
            needs_names = {self.scalar(item) for item in needs.value}
        else:
            needs_names = set()
        if "build" not in needs_names:
            self.error(path, deploy.start_mark.line + 1, "Pages deploy must need build")

        environment = self.mapping_value(deploy, "environment")
        if (
            not isinstance(environment, MappingNode)
            or self.scalar(self.mapping_value(environment, "name")) != "github-pages"
        ):
            self.error(
                path,
                deploy.start_mark.line + 1,
                "Pages deploy must use the github-pages environment",
            )
        dispatch = self.mapping_value(trigger_node, "workflow_dispatch")
        inputs = self.mapping_value(dispatch, "inputs")
        site_mode_input = self.mapping_value(inputs, "site_mode")
        if not isinstance(site_mode_input, MappingNode):
            self.error(
                path,
                dispatch.start_mark.line + 1 if dispatch else None,
                "Pages dispatch needs a site_mode input",
            )
        else:
            mode_options = self.mapping_value(site_mode_input, "options")
            if (
                self.scalar(self.mapping_value(site_mode_input, "type")) != "choice"
                or self.scalar(self.mapping_value(site_mode_input, "default"))
                != "showcase"
                or not isinstance(mode_options, SequenceNode)
                or [self.scalar(option) for option in mode_options.value]
                != ["showcase", "full"]
            ):
                self.error(
                    path,
                    site_mode_input.start_mark.line + 1,
                    "Pages site_mode must be a showcase-defaulted showcase/full choice",
                )
        deploy_input = self.mapping_value(inputs, "deploy")
        if not isinstance(deploy_input, MappingNode):
            self.error(
                path,
                dispatch.start_mark.line + 1 if dispatch else None,
                "Pages dispatch needs a deploy input",
            )
        else:
            if self.scalar(self.mapping_value(deploy_input, "type")) != "boolean":
                self.error(
                    path,
                    deploy_input.start_mark.line + 1,
                    "Pages deploy input must be boolean",
                )
            if self.scalar(self.mapping_value(deploy_input, "default")) != "false":
                self.error(
                    path,
                    deploy_input.start_mark.line + 1,
                    "Pages deploy input must default to false",
                )

        deploy_if = self.scalar(self.mapping_value(deploy, "if"))
        if (
            deploy_if is None
            or re.fullmatch(
                r"\$\{\{\s*github\.event_name\s*==\s*['\"]workflow_dispatch['\"]\s*&&\s*inputs\.site_mode\s*==\s*['\"]showcase['\"]\s*&&\s*inputs\.deploy\s*==\s*true\s*\}\}",
                deploy_if,
            )
            is None
        ):
            self.error(
                path,
                deploy.start_mark.line + 1,
                "Pages deploy must require manual showcase mode with inputs.deploy == true",
            )

        build_actions = self.workflow_actions(build)
        if not PAGES_BUILD_ACTIONS <= build_actions:
            missing = sorted(PAGES_BUILD_ACTIONS - build_actions)
            self.error(
                path,
                build.start_mark.line + 1,
                f"Pages build is missing required actions: {', '.join(missing)}",
            )
        if "actions/upload-pages-artifact" in build_actions:
            self.error(
                path,
                build.start_mark.line + 1,
                "Pages build must hand off a generic artifact before deploy permissions",
            )
        build_steps = self.mapping_value(build, "steps")
        upload_steps = (
            [
                step
                for step in build_steps.value
                if isinstance(step, MappingNode)
                and (self.scalar(self.mapping_value(step, "uses")) or "").rsplit(
                    "@", 1
                )[0]
                == "actions/upload-artifact"
            ]
            if isinstance(build_steps, SequenceNode)
            else []
        )
        upload_condition = re.compile(
            r"\$\{\{\s*steps\.site-mode\.outputs\.mode\s*==\s*['\"]showcase['\"]\s*\}\}"
        )
        if (
            len(upload_steps) != 1
            or upload_condition.fullmatch(
                self.scalar(self.mapping_value(upload_steps[0], "if")) or ""
            )
            is None
        ):
            self.error(
                path,
                build.start_mark.line + 1,
                "Pages may upload exactly one artifact, only for showcase mode",
            )
        build_step_nodes = (
            build_steps.value if isinstance(build_steps, SequenceNode) else []
        )
        mode_producers = [
            (index, step)
            for index, step in enumerate(build_step_nodes)
            if isinstance(step, MappingNode)
            and self.scalar(self.mapping_value(step, "id")) == "site-mode"
        ]
        mode_consumers = [
            (index, step)
            for index, step in enumerate(build_step_nodes)
            if isinstance(step, MappingNode)
            and self.scalar(
                self.mapping_value(self.mapping_value(step, "env"), "SITE_MODE")
            )
            == "${{ steps.site-mode.outputs.mode }}"
        ]
        mode_output = re.compile(r"\$\{\{\s*steps\.site-mode\.outputs\.mode\s*\}\}")
        selector_is_valid = False
        if len(mode_producers) != 1:
            self.error(
                path,
                build.start_mark.line + 1,
                "Pages build needs exactly one site-mode output producer",
            )
        else:
            producer_index, producer = mode_producers[0]
            producer_env = self.mapping_value(producer, "env")
            expected_bindings = {
                "EVENT_NAME": "${{ github.event_name }}",
                "REQUESTED_SITE_MODE": "${{ inputs.site_mode }}",
            }
            for variable, expected in expected_bindings.items():
                if self.scalar(self.mapping_value(producer_env, variable)) != expected:
                    self.error(
                        path,
                        producer.start_mark.line + 1,
                        f"Pages site-mode producer must bind {variable} from {expected}",
                    )
            if (
                self.mapping_value(producer, "if") is not None
                or self.mapping_value(producer, "continue-on-error") is not None
            ):
                self.error(
                    path,
                    producer.start_mark.line + 1,
                    "Pages site-mode producer must always run and cannot be skippable",
                )
            producer_run = self.scalar(self.mapping_value(producer, "run")) or ""
            producer_script = re.sub(
                r"\s+", " ", self.shell_executable_text(producer_run)
            ).strip()
            selector_script = re.compile(
                r'''set -euo pipefail requested_site_mode="\$\{REQUESTED_SITE_MODE:-\}" case "\$\{EVENT_NAME\}" in pull_request\) \[\[ -z "\$\{requested_site_mode\}" \]\] \|\| \{ echo "[^"]*" >&2; exit 1; \} site_mode=full ;; workflow_dispatch\) case "\$\{requested_site_mode\}" in showcase\|full\) site_mode="\$\{requested_site_mode\}" ;; \*\) echo "[^"]*" >&2;? exit 1 ;; esac ;; \*\) echo "[^"]*" >&2;? exit 1 ;; esac printf 'mode=%s\\n' "\$\{site_mode\}" >> "\$\{GITHUB_OUTPUT\}"'''
            )
            selector_is_valid = selector_script.fullmatch(producer_script) is not None
            if not selector_is_valid:
                self.error(
                    path,
                    producer.start_mark.line + 1,
                    "Pages site-mode producer must map PRs to full, validate manual choices, and emit only the validated mode",
                )
            if len(mode_consumers) != 1:
                self.error(
                    path,
                    producer.start_mark.line + 1,
                    "Pages build needs exactly one consumer of the site-mode output",
                )
            elif mode_consumers[0][0] <= producer_index:
                self.error(
                    path,
                    mode_consumers[0][1].start_mark.line + 1,
                    "Pages site-mode output must be consumed after its producer",
                )
        if len(mode_consumers) == 1:
            consumer_index, consumer = mode_consumers[0]
            consumer_env = self.mapping_value(consumer, "env")
            if (
                mode_output.fullmatch(
                    self.scalar(self.mapping_value(consumer_env, "SITE_MODE")) or ""
                )
                is None
            ):
                self.error(
                    path,
                    consumer.start_mark.line + 1,
                    "Pages site-mode consumer must use the validated producer output",
                )
            consumer_run = self.scalar(self.mapping_value(consumer, "run")) or ""
            consumer_script = re.sub(
                r"\s+", " ", self.shell_executable_text(consumer_run)
            ).strip()
            expected_consumer = re.sub(
                r"\s+",
                " ",
                """
                set -euo pipefail
                case "${SITE_MODE}" in
                  showcase) bash scripts/build_docs.sh --showcase-only "$RUNNER_TEMP/blr-pages-site" ;;
                  full) bash scripts/build_docs.sh "$RUNNER_TEMP/blr-pages-site" ;;
                  *) echo "selected Pages mode is invalid" >&2
                    exit 1
                    ;;
                esac
                if [[ "${SITE_MODE}" == showcase ]]; then
                  [[ -s "${RUNNER_TEMP}/blr-pages-site/gallery.json" ]] || {
                    echo "showcase Pages build is missing gallery.json" >&2
                    exit 1
                  }
                  [[ -s "${RUNNER_TEMP}/blr-pages-site/showcase/index.html" ]] || {
                    echo "showcase Pages build is missing the standalone showcase" >&2
                    exit 1
                  }
                  [[ ! -e "${RUNNER_TEMP}/blr-pages-site/blr" && ! -e "${RUNNER_TEMP}/blr-pages-site/blr_sys" ]] || {
                    echo "showcase Pages build unexpectedly contains Rustdoc" >&2
                    exit 1
                  }
                  [[ ! -e "${RUNNER_TEMP}/blr-pages-site/sources" && ! -e "${RUNNER_TEMP}/blr-pages-site/generated-provenance.json" ]] || {
                    echo "showcase Pages build unexpectedly contains source material" >&2
                    exit 1
                  }
                else
                  [[ -s "${RUNNER_TEMP}/blr-pages-site/gallery.json" ]] || {
                    echo "full Pages build is missing gallery.json" >&2
                    exit 1
                  }
                  [[ -s "${RUNNER_TEMP}/blr-pages-site/showcase/index.html" ]] || {
                    echo "full Pages build is missing the standalone showcase" >&2
                    exit 1
                  }
                  [[ -s "${RUNNER_TEMP}/blr-pages-site/blr/index.html" && -s "${RUNNER_TEMP}/blr-pages-site/blr_sys/index.html" ]] || {
                    echo "full Pages build is missing public Rustdoc" >&2
                    exit 1
                  }
                  [[ -s "${RUNNER_TEMP}/blr-pages-site/sources/procedural_asset.rs" ]] || {
                    echo "full Pages build is missing example source" >&2
                    exit 1
                  }
                fi
                """,
            ).strip()
            if expected_consumer != consumer_script:
                self.error(
                    path,
                    consumer.start_mark.line + 1,
                    "Pages site-mode consumer must route modes, verify mode-specific outputs, and contain no extra commands",
                )
            if len(mode_producers) == 1 and len(upload_steps) == 1:
                upload_index = next(
                    index
                    for index, step in enumerate(build_step_nodes)
                    if step is upload_steps[0]
                )
                if upload_index <= consumer_index:
                    self.error(
                        path,
                        upload_steps[0].start_mark.line + 1,
                        "Pages showcase artifact upload must follow mode selection and export",
                    )
        if "actions/checkout" not in build_actions:
            self.error(
                path, build.start_mark.line + 1, "Pages build must check out the source"
            )
        if not any(
            "scripts/build_docs" in value
            for value in self.scalar_values(build)
            if isinstance(value, str)
        ):
            self.error(
                path,
                build.start_mark.line + 1,
                "Pages build must invoke scripts/build_docs",
            )
        deploy_actions = self.workflow_actions(deploy)
        if not PAGES_DEPLOY_ACTIONS <= deploy_actions:
            missing = sorted(PAGES_DEPLOY_ACTIONS - deploy_actions)
            self.error(
                path,
                deploy.start_mark.line + 1,
                f"Pages deploy is missing required actions: {', '.join(missing)}",
            )
        if "actions/checkout" in deploy_actions:
            self.error(
                path,
                deploy.start_mark.line + 1,
                "Pages deploy must not check out source",
            )
        # upload-pages-artifact v5 drops dotfiles unless asked; the showcase artifact
        # carries .nojekyll and is uploaded with include-hidden-files, so keep its bytes.
        deploy_steps = self.mapping_value(deploy, "steps")
        for step in (
            deploy_steps.value if isinstance(deploy_steps, SequenceNode) else []
        ):
            uses = self.scalar(self.mapping_value(step, "uses")) or ""
            if uses.rsplit("@", 1)[0] != "actions/upload-pages-artifact":
                continue
            hidden = self.scalar(
                self.mapping_value(
                    self.mapping_value(step, "with"), "include-hidden-files"
                )
            )
            if (hidden or "").strip() != "true":
                self.error(
                    path,
                    step.start_mark.line + 1,
                    "Pages upload must keep the artifact's hidden files "
                    "(include-hidden-files: true)",
                )

        def guard_step(job: MappingNode, job_name: str, manual_only: bool) -> None:
            steps = self.mapping_value(job, "steps")
            if not isinstance(steps, SequenceNode) or not steps.value:
                self.error(
                    path,
                    job.start_mark.line + 1,
                    f"Pages {job_name} needs a guard as its first step",
                )
                return
            first = steps.value[0]
            if not isinstance(first, MappingNode):
                self.error(
                    path,
                    job.start_mark.line + 1,
                    f"Pages {job_name} guard must be a step mapping",
                )
                return
            if self.mapping_value(first, "uses") is not None:
                self.error(
                    path,
                    first.start_mark.line + 1,
                    f"Pages {job_name} guard must run before any action",
                )
            if self.mapping_value(first, "continue-on-error") is not None:
                self.error(
                    path,
                    first.start_mark.line + 1,
                    f"Pages {job_name} guard must not be skippable",
                )
            condition = self.scalar(self.mapping_value(first, "if"))
            manual_condition = re.compile(
                r"\$\{\{\s*github\.event_name\s*==\s*['\"]workflow_dispatch['\"]\s*\}\}"
            )
            if manual_only:
                if condition is None or manual_condition.fullmatch(condition) is None:
                    self.error(
                        path,
                        first.start_mark.line + 1,
                        f"Pages {job_name} guard must run for manual dispatch",
                    )
            elif condition is not None:
                self.error(
                    path,
                    first.start_mark.line + 1,
                    f"Pages {job_name} guard must not be skippable",
                )
            guard = self.scalar(self.mapping_value(first, "run"))
            if guard is None:
                self.error(
                    path,
                    first.start_mark.line + 1,
                    f"Pages {job_name} guard needs executable run text",
                )
                return
            env = self.mapping_value(first, "env")
            alias_env = {
                "EVENT_NAME": "${{ github.event_name }}",
                "REPOSITORY": "${{ github.repository }}",
                "REPOSITORY_PRIVATE": "${{ github.event.repository.private }}",
                "REF": "${{ github.ref }}",
                "WORKFLOW_REF": "${{ github.workflow_ref }}",
            }
            if job_name == "deploy":
                alias_env["DEPLOY_REQUESTED"] = "${{ inputs.deploy }}"
            guard = self.shell_executable_text(guard)
            alias_used = all(
                re.search(rf"\b{re.escape(variable)}\b", guard)
                for variable in alias_env
            )
            if alias_used:
                shell_names = {variable: variable for variable in alias_env}
                bindings = alias_env
            else:
                shell_names = {
                    "EVENT_NAME": "GITHUB_EVENT_NAME",
                    "REPOSITORY": "GITHUB_REPOSITORY",
                    "REPOSITORY_PRIVATE": "GITHUB_REPOSITORY_PRIVATE",
                    "REF": "GITHUB_REF",
                    "WORKFLOW_REF": "GITHUB_WORKFLOW_REF",
                }
                if job_name == "deploy":
                    shell_names["DEPLOY_REQUESTED"] = "INPUTS_DEPLOY"
                bindings = {
                    "GITHUB_REPOSITORY_PRIVATE": "${{ github.event.repository.private }}"
                }
                if job_name == "deploy":
                    bindings["INPUTS_DEPLOY"] = "${{ inputs.deploy }}"
            site_mode_name = "SITE_MODE" if alias_used else "INPUTS_SITE_MODE"
            deploy_name = "DEPLOY_REQUESTED" if alias_used else "INPUTS_DEPLOY"
            bindings[site_mode_name] = "${{ inputs.site_mode }}"
            bindings[deploy_name] = "${{ inputs.deploy }}"
            shell_names["SITE_MODE"] = site_mode_name
            shell_names["DEPLOY_REQUESTED"] = deploy_name
            expected_values = {
                "EVENT_NAME": "workflow_dispatch",
                "REPOSITORY": "AndrejOrsula/blr",
                "REPOSITORY_PRIVATE": "false",
                "REF": "refs/heads/main",
                "WORKFLOW_REF": "AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
                "DEPLOY_REQUESTED": "true",
            }
            if job_name == "deploy":
                expected_values["SITE_MODE"] = "showcase"
            for variable, expression in bindings.items():
                if self.scalar(self.mapping_value(env, variable)) != expression:
                    self.error(
                        path,
                        first.start_mark.line + 1,
                        f"Pages {job_name} guard must bind {variable} from {expression}",
                    )
            for variable, expected in expected_values.items():
                if variable not in shell_names:
                    continue
                comparison = re.compile(
                    rf"\[\[.*?\b{re.escape(shell_names[variable])}\b.*?(?:==|!=).*?{re.escape(expected)}.*?\]\]",
                    re.DOTALL,
                )
                if comparison.search(guard) is None:
                    self.error(
                        path,
                        first.start_mark.line + 1,
                        f"Pages {job_name} guard must check {variable} against {expected}",
                    )
            if job_name == "build":
                mode = re.escape(f'"${{{shell_names["SITE_MODE"]}}}"')
                deploy_requested = re.escape(
                    f'"${{{shell_names["DEPLOY_REQUESTED"]}}}"'
                )
                allowed_modes = re.compile(
                    rf"\[\[\s*{mode}\s*==\s*showcase\s*\|\|\s*{mode}\s*==\s*full\s*\]\]"
                )
                reject_full_deploy = re.compile(
                    rf"\[\[\s*{mode}\s*==\s*full\s*&&\s*{deploy_requested}\s*==\s*true\s*\]\]"
                )
                if allowed_modes.search(guard) is None:
                    self.error(
                        path,
                        first.start_mark.line + 1,
                        "Pages build guard must allow only showcase and full modes",
                    )
                if reject_full_deploy.search(guard) is None:
                    self.error(
                        path,
                        first.start_mark.line + 1,
                        "Pages build guard must reject full-mode deployment before checkout",
                    )
            else:
                mode = re.escape(f'"${{{shell_names["SITE_MODE"]}}}"')
                showcase_mode = re.compile(rf"\[\[\s*{mode}\s*==\s*showcase\s*\]\]")
                if showcase_mode.search(guard) is None:
                    self.error(
                        path,
                        first.start_mark.line + 1,
                        "Pages deploy guard must require showcase mode",
                    )
            if not re.search(r"\bexit\s+1\b", guard):
                self.error(
                    path,
                    first.start_mark.line + 1,
                    f"Pages {job_name} guard must fail with exit 1",
                )

        guard_step(build, "build", manual_only=True)
        guard_step(deploy, "deploy", manual_only=False)

    def workflow_cargo_isolation_policy(self, path: Path, workflow: Node) -> None:
        """Make every trusted-runner workflow reset ambient Cargo configuration.

        Only the workflow's own ``env`` covers every job, so it must set each one
        exactly (an empty value quoted, since a bare one is YAML null), and no job or
        step ``env`` may change one.
        """

        def isolated(value: Node | None, expected: str) -> bool:
            return (
                isinstance(value, ScalarNode)
                and value.value == expected
                and (bool(expected) or value.style in {'"', "'"})
            )

        if path.name not in CARGO_ISOLATION_WORKFLOWS:
            return
        env = self.mapping_value(workflow, "env")
        line = env.start_mark.line + 1 if env is not None else None
        for name, expected in CARGO_ISOLATION_ENV.items():
            if not isolated(self.mapping_value(env, name), expected):
                self.error(
                    path,
                    line,
                    f"workflow env must set {name}: {expected!r} to reset ambient Cargo config",
                )
        jobs = self.mapping_value(workflow, "jobs")
        for job_key, job in self.pairs(jobs):
            steps = self.mapping_value(job, "steps")
            scopes = [job, *(steps.value if isinstance(steps, SequenceNode) else [])]
            for scope in scopes:
                for key, value in self.pairs(self.mapping_value(scope, "env")):
                    name = self.scalar(key)
                    if name in CARGO_ISOLATION_ENV and not isolated(
                        value, CARGO_ISOLATION_ENV[name]
                    ):
                        self.error(
                            path,
                            key.start_mark.line + 1,
                            f"job {self.scalar(job_key)!r} must not change {name}",
                        )

    def workflow_trust_policy(self, path: Path, node: Node) -> None:
        """Enforce event/secret boundaries from the parsed workflow tree.

        Text scans of workflow source miss flow maps and aliases. Conversely,
        this policy only treats YAML scalar values as executable policy data, so
        comments and filenames cannot accidentally authorize a credential.
        """

        actions = self.workflow_actions(node)
        if path.name == "pages.yml" or actions & PAGES_WORKFLOW_ACTIONS:
            self.pages_workflow_policy(path, node, actions)

        triggers, trigger_node = self.workflow_triggers(node)
        if "pull_request_target" in triggers:
            self.error(path, None, "pull_request_target is forbidden")
        if path.name in NAMED_WORKFLOWS:
            permissions = self.mapping_value(node, "permissions")
            if self.scalar(self.mapping_value(permissions, "contents")) != "read":
                self.error(
                    path, None, "workflow needs top-level permissions.contents: read"
                )
        if path.name in PR_VALIDATION_WORKFLOWS:
            if "pull_request" not in triggers:
                self.error(path, None, "validation workflow must handle pull_request")
            if "release" in triggers:
                self.error(path, None, "validation workflow must not handle release")
            named = {
                credential
                for value in self.scalar_values(node)
                for credential in CREDENTIAL_NAMES
                if credential in value
            }
            for credential in sorted(named):
                self.error(
                    path, None, f"validation workflow must not name {credential}"
                )

        # GitHub expressions support dot and bracket property access, dynamic
        # bracket expressions, and passing the complete ``secrets`` context to
        # a function such as ``toJSON``. A property-only scan misses the latter
        # two forms, allowing credentials into an otherwise untrusted job.
        secret_property_ref = re.compile(
            r"\bsecrets\s*(?:\.\s*[A-Za-z_][A-Za-z0-9_]*|\[\s*[^\]\n]*\])"
        )
        expression_ref = re.compile(r"\$\{\{(?:(?!\}\}).)*\}\}", re.DOTALL)
        secret_context_ref = re.compile(r"\bsecrets\b")

        def has_secret_reference(current: Node | None, seen: set[int]) -> bool:
            if current is None:
                return False
            identity = id(current)
            if identity in seen:
                return False
            seen.add(identity)
            if isinstance(current, ScalarNode):
                if secret_property_ref.search(current.value):
                    return True
                return any(
                    secret_context_ref.search(expression.group(0))
                    for expression in expression_ref.finditer(current.value)
                )
            if isinstance(current, MappingNode):
                for key, value in current.value:
                    if (
                        self.scalar(key) == "secrets"
                        and self.scalar(value) == "inherit"
                    ):
                        return True
                    if has_secret_reference(key, seen) or has_secret_reference(
                        value, seen
                    ):
                        return True
            elif isinstance(current, SequenceNode):
                return any(has_secret_reference(item, seen) for item in current.value)
            return False

        has_secret = has_secret_reference(node, set())
        if not has_secret:
            return

        # A secret in workflow or job env reaches every step in scope,
        # including third-party actions; a step holds it only for itself.
        if has_secret_reference(self.mapping_value(node, "env"), set()):
            self.error(
                path,
                None,
                "workflow env holds a secret; keep credentials step-scoped",
            )
        for key, job in self.pairs(self.mapping_value(node, "jobs")):
            if has_secret_reference(self.mapping_value(job, "env"), set()):
                self.error(
                    path,
                    None,
                    f"job {self.scalar(key)!r} env holds a secret; keep credentials step-scoped",
                )

        if "pull_request" in triggers or "pull_request_target" in triggers:
            self.error(
                path,
                None,
                "untrusted workflow must not reference secrets",
            )
            return

        if not isinstance(trigger_node, MappingNode):
            self.error(
                path, None, "credential-bearing workflow needs a mapped event allowlist"
            )
            return

        permissions = self.mapping_value(node, "permissions")
        if self.scalar(self.mapping_value(permissions, "contents")) != "read":
            self.error(
                path,
                None,
                "credential-bearing workflow needs permissions.contents: read",
            )

        if (
            "workflow_dispatch" in triggers
            and "release" not in triggers
            and "push" not in triggers
        ):
            if triggers != {"workflow_dispatch"}:
                self.error(
                    path,
                    None,
                    "manual credential workflow has an unapproved event allowlist",
                )
            dispatch = self.mapping_value(trigger_node, "workflow_dispatch")
            if not isinstance(dispatch, MappingNode):
                self.error(
                    path,
                    None,
                    "manual credential workflow needs a mapped dispatch input allowlist",
                )
            else:
                inputs = self.mapping_value(dispatch, "inputs")
                if not isinstance(inputs, MappingNode):
                    self.error(
                        path,
                        None,
                        "manual credential workflow needs mapped release inputs",
                    )
            self.guard_job(
                path,
                node,
                "trusted-ref",
                "Enforce trusted release dispatch and source inputs",
                (
                    "GITHUB_EVENT_NAME",
                    "RELEASE_REPOSITORY_PRIVATE",
                    "github.event.repository.private",
                    "GITHUB_REF",
                    "GITHUB_WORKFLOW_SHA",
                    "GITHUB_WORKFLOW_REF",
                    "AndrejOrsula/blr",
                    "RELEASE_TAG",
                    "RELEASE_SHA",
                    "RELEASE_TARGET",
                    "refs/heads/main|refs/heads/dev",
                    "git show-ref",
                ),
            )
            self.guard_job(
                path,
                node,
                "source-identity",
                "Enforce approved public source inputs",
                (
                    "PUBLIC_REPOSITORY",
                    "AndrejOrsula/blr",
                    "PUBLIC_BRANCH",
                    "main",
                    "RELEASE_TAG",
                    "RELEASE_SHA",
                    "refs/tags/",
                    "git show-ref",
                ),
            )
        elif "release" in triggers:
            self.error(
                path,
                None,
                "release credential workflows are forbidden; use workflow_dispatch",
            )
        elif "push" in triggers:
            if triggers - {"push", "workflow_dispatch", "schedule"}:
                self.error(
                    path,
                    None,
                    "branch credential workflow has an unapproved event allowlist",
                )
            push = self.mapping_value(trigger_node, "push")
            branches = self.mapping_value(push, "branches")
            branch_names = (
                {item.value for item in branches.value if isinstance(item, ScalarNode)}
                if isinstance(branches, SequenceNode)
                else set()
            )
            if branch_names != {"main", "dev"}:
                self.error(
                    path,
                    None,
                    "branch credential workflow must allow exactly main and dev",
                )
            self.guard_job(
                path,
                node,
                "drift",
                "Enforce trusted drift ref",
                (
                    "GITHUB_EVENT_NAME",
                    "GITHUB_REF",
                    "push",
                    "workflow_dispatch",
                    "schedule",
                    "refs/heads/main|refs/heads/dev",
                ),
            )
        else:
            self.error(
                path,
                None,
                "credential-bearing workflow has no trusted event allowlist",
            )

    def guard_job(
        self,
        path: Path,
        workflow: Node,
        job_name: str,
        guard_step_name: str,
        required_checks: tuple[str, ...],
    ) -> None:
        """Require a trusted event/ref guard to run instead of being a job skip."""

        jobs = self.mapping_value(workflow, "jobs")
        guard = self.mapping_value(jobs, job_name)
        if not isinstance(guard, MappingNode):
            self.error(path, None, f"credential workflow needs guard job {job_name!r}")
            return
        if self.mapping_value(guard, "if") is not None:
            self.error(
                path,
                None,
                f"guard job {job_name!r} must not use a job-level if condition",
            )
        steps = self.mapping_value(guard, "steps")
        if not isinstance(steps, SequenceNode):
            self.error(path, None, f"guard job {job_name!r} needs executable steps")
            return
        guard_index: int | None = None
        for index, step in enumerate(steps.value):
            if not isinstance(step, MappingNode):
                continue
            name = self.scalar(self.mapping_value(step, "name"))
            if name == guard_step_name:
                guard_index = index
                break
        if guard_index is None:
            self.error(
                path,
                None,
                f"guard job {job_name!r} needs step {guard_step_name!r}",
            )
            return
        if any(
            isinstance(step, MappingNode)
            and self.mapping_value(step, "uses") is not None
            for step in steps.value[:guard_index]
        ):
            self.error(
                path,
                None,
                f"guard job {job_name!r} uses an action before its event/ref guard",
            )
        # A shell variable bound in step env proves nothing until a script
        # tests it; only `github.` expression contexts may live outside `run`.
        guard_text = "\n".join(self.scalar_values(guard))
        run_text = "\n".join(
            self.scalar(self.mapping_value(step, "run")) or ""
            for step in steps.value
            if isinstance(step, MappingNode)
        )
        for required in required_checks:
            searched = guard_text if required.startswith("github.") else run_text
            if required not in searched:
                self.error(
                    path,
                    None,
                    f"guard job {job_name!r} lacks executable check {required!r}",
                )

    def check_workflows(self) -> None:
        directory = self.root / ".github" / "workflows"
        if not directory.is_dir():
            self.error(directory, None, "workflow directory is missing")
            return
        files = sorted(
            path
            for path in directory.rglob("*")
            if path.is_file() and path.suffix.lower() in {".yml", ".yaml"}
        )
        if not files:
            self.error(directory, None, "no workflow YAML files found")
            return
        for path in files:
            node, text = self.load(path, workflow=True)
            if node is not None and text is not None:
                self.workflow_runner_policy(path, node)
                self.workflow_cargo_isolation_policy(path, node)
                self.workflow_trust_policy(path, node)
                self.walk_workflow(path, text, node)

    def check_precommit(self) -> None:
        path = self.root / ".pre-commit-config.yaml"
        node, text = self.load(path)
        if node is None or text is None:
            return
        repos = self.value_for(node, "repos")
        if not isinstance(repos, SequenceNode):
            self.error(path, None, "repos must be a YAML sequence")
            return
        lines = text.splitlines()
        for entry in repos.value:
            if not isinstance(entry, MappingNode):
                self.error(
                    path,
                    entry.start_mark.line + 1,
                    "pre-commit repo entry must be a mapping",
                )
                continue
            repo_node = self.value_for(entry, "repo")
            repo = self.scalar(repo_node)
            if repo is None:
                self.error(
                    path, entry.start_mark.line + 1, "pre-commit repo must be a scalar"
                )
                continue
            if repo != "local":
                rev_node = self.value_for(entry, "rev")
                revision = self.scalar(rev_node)
                line = (
                    rev_node.start_mark.line + 1
                    if rev_node is not None
                    else entry.start_mark.line + 1
                )
                if revision is None or not SHA_RE.fullmatch(revision.strip()):
                    self.error(
                        path, line, f"external hook {repo} must use a full commit SHA"
                    )
                comment = (
                    self.comment_on_line(lines, rev_node.start_mark.line)
                    if rev_node
                    else ""
                )
                if not self.has_release_identity(comment):
                    self.error(
                        path,
                        line,
                        f"external hook {repo} needs a release/version comment",
                    )
            hooks = self.value_for(entry, "hooks")
            if not isinstance(hooks, SequenceNode):
                self.error(
                    path,
                    entry.start_mark.line + 1,
                    f"pre-commit repo {repo} needs hooks",
                )
                continue
            for hook in hooks.value:
                if not isinstance(hook, MappingNode):
                    self.error(
                        path,
                        hook.start_mark.line + 1,
                        f"external hook {repo} entry must be a mapping",
                    )
                    continue
                # `entry` is executable shell source. Inspect it for every hook,
                # including local hooks and IDs unknown to this checker. External
                # manifests may provide an entry for a custom ID, and joining the
                # declared args here closes the `entry: cargo` + `args: [test]`
                # split-command bypass.
                entry_node = self.value_for(hook, "entry")
                args_node = self.value_for(hook, "args")
                entry_text = self.scalar(entry_node)
                if entry_node is not None and entry_text is None:
                    self.error(
                        path,
                        entry_node.start_mark.line + 1,
                        "pre-commit hook entry must be a scalar executable",
                    )
                argument_text: list[str] = []
                if args_node is not None:
                    if not isinstance(args_node, SequenceNode):
                        self.error(
                            path,
                            args_node.start_mark.line + 1,
                            "pre-commit hook args must be a sequence",
                        )
                    else:
                        for item in args_node.value:
                            argument = self.scalar(item)
                            if argument is None:
                                self.error(
                                    path,
                                    item.start_mark.line + 1,
                                    "pre-commit hook args must contain scalar values",
                                )
                            else:
                                argument_text.append(shlex.quote(argument))
                if entry_text is not None:
                    command = entry_text
                    if argument_text:
                        command = f"{command} {' '.join(argument_text)}"
                    self.cargo_commands(
                        path,
                        entry_node.start_mark.line + 1,
                        command,
                    )
                hook_id_node = self.value_for(hook, "id")
                hook_id = self.scalar(hook_id_node)
                if hook_id not in {
                    "cargo-update",
                    "cargo-clippy",
                    "cargo-check",
                    "cargo-test",
                    "cargo-test-doc",
                    "cargo-doc",
                }:
                    continue
                args = self.value_for(hook, "args")
                if not isinstance(args, SequenceNode) or "--locked" not in {
                    self.scalar(item) for item in args.value
                }:
                    self.error(
                        path,
                        (
                            hook_id_node.start_mark.line + 1
                            if hook_id_node
                            else hook.start_mark.line + 1
                        ),
                        f"pre-commit hook {hook_id} must pass --locked",
                    )

    @staticmethod
    def shell_without_comments(text: str) -> str:
        """Remove active shell comments while retaining quoted ``#`` values."""

        output: list[str] = []
        quote: str | None = None
        escaped = False
        comment = False
        for index, char in enumerate(text):
            if comment:
                if char in "\r\n":
                    comment = False
                    output.append(char)
                continue
            if quote == "'":
                output.append(char)
                if char == "'":
                    quote = None
                continue
            if quote == '"':
                output.append(char)
                if escaped:
                    escaped = False
                elif char == "\\":
                    escaped = True
                elif char == '"':
                    quote = None
                continue
            if char in {"'", '"'}:
                quote = char
                output.append(char)
                continue
            if char == "#" and (
                index == 0 or text[index - 1].isspace() or text[index - 1] in ";|&()"
            ):
                comment = True
                continue
            output.append(char)
        return "".join(output)

    def check_hashed_requirements(
        self, path: Path, required_package: str, inventory_name: str
    ) -> None:
        """Require exact, wheel-hashed records in a consumed requirements inventory."""

        try:
            text = path.read_text(encoding="utf-8")
        except OSError as error:
            self.error(
                path, None, f"cannot read {inventory_name} requirements: {error}"
            )
            return

        records: list[tuple[int, str]] = []
        parts: list[str] = []
        start_line: int | None = None
        for line_number, raw_line in enumerate(text.splitlines(), 1):
            value = raw_line.strip()
            if not value or value.startswith("#"):
                continue
            if start_line is None:
                start_line = line_number
            continuation = value.endswith("\\")
            if continuation:
                value = value[:-1].rstrip()
            parts.append(value)
            if not continuation:
                records.append((start_line, " ".join(parts)))
                parts = []
                start_line = None
        if parts:
            self.error(
                path,
                start_line,
                f"{inventory_name} requirement record has an unterminated continuation",
            )

        seen: set[str] = set()
        required_records = 0
        for line_number, record in records:
            fields = record.split()
            if len(fields) < 2 or "==" not in fields[0]:
                self.error(
                    path,
                    line_number,
                    f"every {inventory_name} requirement must pin a package version and wheel hash",
                )
                continue
            name, version = fields[0].split("==", 1)
            if not REQUIREMENT_NAME_RE.fullmatch(
                name
            ) or not REQUIREMENT_VERSION_RE.fullmatch(version):
                self.error(
                    path,
                    line_number,
                    f"invalid exact {inventory_name} requirement {fields[0]!r}",
                )
                continue
            normalized_name = name.lower().replace("_", "-").replace(".", "-")
            if normalized_name in seen:
                self.error(path, line_number, f"duplicate requirement {name!r}")
            seen.add(normalized_name)
            if not all(REQUIREMENT_HASH_RE.fullmatch(field) for field in fields[1:]):
                self.error(
                    path,
                    line_number,
                    f"requirement {name!r} must use only lowercase SHA-256 wheel hashes",
                )
            normalized_required = (
                required_package.lower().replace("_", "-").replace(".", "-")
            )
            if normalized_name == normalized_required:
                required_records += 1

        if required_records != 1:
            self.error(
                path,
                None,
                f"{inventory_name} requirements must contain exactly one {required_package}==... record",
            )

    def check_precommit_requirements(self, path: Path) -> None:
        """Require exact, wheel-hashed package records for the local runner."""

        self.check_hashed_requirements(path, "pre-commit", "pre-commit")

    def check_parser_requirements(self) -> None:
        path = self.root / "scripts" / "supply_chain_parser_requirements.txt"
        if not path.is_file():
            self.error(path, None, "pinned parser requirements are missing")
            return
        self.check_hashed_requirements(path, "PyYAML", "supply-chain parser")

    def check_advisory_requirements(self) -> None:
        path = self.root / "scripts" / "advisory_requirements.txt"
        if not path.is_file():
            self.error(path, None, "pinned advisory auditor requirements are missing")
            return
        self.check_hashed_requirements(path, "pip-audit", "advisory auditor")

    def check_git_hook_installer(self) -> None:
        installer = self.root / ".git_hooks" / "install.bash"
        requirements = self.root / "scripts" / "pre_commit_requirements.txt"
        if not installer.is_file():
            self.error(installer, None, "pinned pre-commit installer is missing")
        if not requirements.is_file():
            self.error(requirements, None, "pinned pre-commit requirements are missing")
        else:
            self.check_precommit_requirements(requirements)
        if not installer.is_file():
            return
        try:
            text = installer.read_text(encoding="utf-8")
        except OSError as error:
            self.error(installer, None, f"cannot read pre-commit installer: {error}")
            return

        source = self.shell_without_comments(text)
        normalized = re.sub(r"\\(?:\r\n|\n)", " ", source)
        if not re.search(r"(?m)^\s*set\s+-euo\s+pipefail\s*$", source):
            self.error(
                installer,
                2,
                "pre-commit installer must enable strict shell failure handling",
            )
        if not re.search(
            r'(?m)^\s*PYTHON_BIN\s*=\s*"\$\{PYO3_PYTHON:-python3\}"\s*$',
            source,
        ):
            self.error(
                installer,
                None,
                "pre-commit installer must use PYO3_PYTHON with a python3 fallback",
            )

        pip_matches = list(re.finditer(r"\bpip\s+install\b", normalized))
        pip_command = ""
        if len(pip_matches) != 1:
            self.error(
                installer,
                None,
                "pre-commit installer must contain exactly one pip install command",
            )
        else:
            pip_match = pip_matches[0]
            approved = re.search(
                r'"?\$\{PYTHON_BIN\}"?\s+-m\s+pip\s+install\b',
                normalized,
            )
            if approved is None:
                self.error(
                    installer,
                    None,
                    "pre-commit installer must invoke pip through ${PYTHON_BIN} -m",
                )
            else:
                tail = normalized[pip_match.start() :]
                boundary = re.search(r"[\n;|&]", tail)
                pip_command = tail if boundary is None else tail[: boundary.start()]
            for flag in (
                "--user",
                "--disable-pip-version-check",
                "--no-cache-dir",
                "--require-hashes",
                "--only-binary=:all:",
            ):
                if not re.search(rf"(?<!\S){re.escape(flag)}(?!\S)", pip_command):
                    self.error(
                        installer,
                        None,
                        f"pinned pre-commit pip command must pass {flag}",
                    )
            if not re.search(
                r'--requirement\s+"?\$\{REPOSITORY_DIR\}/scripts/pre_commit_requirements\.txt"?(?=\s|$)',
                pip_command,
            ):
                self.error(
                    installer,
                    None,
                    "pinned pre-commit pip command must use repository requirements",
                )

        module_matches = list(
            re.finditer(
                r'"?\$\{PYTHON_BIN\}"?\s+-m\s+pre_commit\s+install\b',
                normalized,
            )
        )
        if len(module_matches) != 1:
            self.error(
                installer,
                None,
                "pre-commit installer must invoke the pinned module through ${PYTHON_BIN} -m",
            )
        else:
            module_tail = normalized[module_matches[0].start() :]
            boundary = re.search(r"[\n;|&]", module_tail)
            module_command = (
                module_tail if boundary is None else module_tail[: boundary.start()]
            )
            if "--install-hooks" not in module_command:
                self.error(
                    installer,
                    None,
                    "pre-commit installer must install hook environments",
                )
            if not re.search(
                r'--config\s+"?\$\{REPOSITORY_DIR\}/\.pre-commit-config\.yaml"?(?=\s|$)',
                module_command,
            ):
                self.error(
                    installer,
                    None,
                    "pre-commit installer must use the repository hook configuration",
                )
        if re.search(r"\bpre-commit\s+install\b", normalized):
            self.error(
                installer,
                None,
                "pre-commit executable PATH invocation is forbidden; use python -m pre_commit",
            )
        if re.search(r"\bcommand\s+-v\s+pre-commit\b", normalized):
            self.error(
                installer,
                None,
                "pre-commit installer must not trust PATH detection",
            )

    def check_scripts(self) -> None:
        for relative in (
            "scripts/package_gate.sh",
            "scripts/run_live_tests.sh",
            "scripts/collect_live_tests.sh",
            "scripts/live_runner.lib.sh",
        ):
            path = self.root / relative
            if not path.is_file():
                self.error(path, None, "script is missing")
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except OSError as error:
                self.error(path, None, f"cannot read script: {error}")
                continue
            self.cargo_commands(path, 1, text)

    def run(self) -> int:
        self.check_workflows()
        self.check_precommit()
        self.check_git_hook_installer()
        self.check_parser_requirements()
        self.check_advisory_requirements()
        self.check_scripts()
        for error in self.errors:
            print(f"ERROR: {error}", file=sys.stderr)
        if self.errors:
            return 1
        print(
            "strict YAML policy: PASS — workflow actions/toolchains/Python/Cargo and "
            "pre-commit refs and the local hashed installer are semantically checked",
        )
        return 0


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} REPOSITORY_ROOT", file=sys.stderr)
        return 2
    return Policy(Path(sys.argv[1]).resolve()).run()


if __name__ == "__main__":
    raise SystemExit(main())
