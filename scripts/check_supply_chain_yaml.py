#!/usr/bin/env python3
"""Check public dependency pins and workflow action identities."""

from __future__ import annotations

import re
import shlex
import sys
from pathlib import Path
from typing import Any

try:
    import yaml
except ImportError as error:
    raise SystemExit(
        "PyYAML is required; install scripts/supply_chain_parser_requirements.txt"
    ) from error

ACTION_SHA = re.compile(r"[A-Fa-f0-9]{40}")
PINNED_REQUIREMENT = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.-]*==[^\s;]+$")
CARGO_RESOLVER_COMMANDS = {
    "check",
    "test",
    "clippy",
    "build",
    "doc",
    "run",
    "metadata",
    "fetch",
}
CARGO_GLOBAL_OPTIONS_WITH_VALUES = {"--color", "-C", "--config", "-Z", "--explain"}


def shell_segments(script: str) -> list[list[str]] | None:
    """Tokenize a bounded shell script at top-level control separators."""
    flattened = re.sub(r"\\\s*\n\s*", " ", script)
    try:
        lexer = shlex.shlex(flattened, posix=True, punctuation_chars=";&|\n")
        lexer.whitespace_split = True
        lexer.commenters = "#"
        tokens = list(lexer)
    except ValueError:
        return None

    segments: list[list[str]] = [[]]
    for token in tokens:
        if token and all(char in ";&|" for char in token):
            if segments[-1]:
                segments.append([])
        else:
            segments[-1].append(token)
    return [segment for segment in segments if segment]


def command_parts(argv: list[str]) -> tuple[str, list[str]]:
    """Return the executable and arguments after common shell launch prefixes."""
    while argv and argv[0] in {"if", "!", "time", "then", "do", "exec"}:
        argv = argv[1:]
    argv = skip_assignments(argv)
    if argv and argv[0] == "env":
        argv = skip_assignments(argv[1:])
    if argv and argv[0] == "command":
        argv = argv[1:]
    if not argv:
        return "", []
    return argv[0].rsplit("/", 1)[-1], argv[1:]


def skip_assignments(argv: list[str]) -> list[str]:
    """Skip shell environment assignments preceding a command."""
    while argv and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*=.*", argv[0]):
        argv = argv[1:]
    return argv


def shell_body(executable: str, args: list[str]) -> str | None:
    """Get a `-c` body from an explicitly invoked shell."""
    if executable not in {"bash", "sh", "dash", "zsh"}:
        return None
    for index, option in enumerate(args):
        if option == "-c" or (option.startswith("-") and "c" in option[1:]):
            return args[index + 1] if index + 1 < len(args) else ""
    return ""


def consume_cargo_option(args: list[str]) -> tuple[list[str], bool, bool]:
    """Consume one global Cargo option; return args, lock status, consumed."""
    option = args[0]
    if option in {"--locked", "--frozen"}:
        return args[1:], True, True
    if option in CARGO_GLOBAL_OPTIONS_WITH_VALUES:
        return args[2:], False, True
    if option.startswith("-"):
        return args[1:], False, True
    return args, False, False


def cargo_subcommand(args: list[str]) -> tuple[str, list[str], bool]:
    """Return Cargo subcommand, its arguments, and a global lock flag."""
    while args and args[0].startswith("+"):
        args = args[1:]
    global_locked = False
    while args:
        args, locked, consumed = consume_cargo_option(args)
        global_locked |= locked
        if not consumed:
            break
    return (args[0], args, global_locked) if args else ("", [], global_locked)


def cargo_is_locked(args: list[str], global_locked: bool) -> bool:
    """Check Cargo arguments before the `--` passthrough boundary."""
    if global_locked:
        return True
    cargo = args
    passthrough = cargo.index("--") if "--" in cargo else len(cargo)
    return any(option in {"--locked", "--frozen"} for option in cargo[:passthrough])


def cargo_lock_error(argv: list[str], depth: int = 0) -> str | None:
    """Return one lock-policy violation for a shell command, if present."""
    executable, args = command_parts(argv)
    body = shell_body(executable, args)
    if body is not None:
        nested = cargo_commands_missing_locked(body, depth + 1) if body else []
        return nested[0] if nested else None
    if executable != "cargo":
        return None
    command, cargo_args, global_locked = cargo_subcommand(args)
    if command not in CARGO_RESOLVER_COMMANDS or cargo_is_locked(
        cargo_args, global_locked
    ):
        return None
    return f"cargo {command} command lacks --locked"


def cargo_commands_missing_locked(script: str, depth: int = 0) -> list[str]:
    """Find resolver Cargo invocations missing a real --locked argv token."""
    if depth > 4:
        return ["shell nesting exceeds the supported depth"]
    segments = shell_segments(script)
    if segments is None:
        return ["could not tokenize shell command"]
    errors = []
    for argv in segments:
        error = cargo_lock_error(argv, depth)
        if error:
            errors.append(error)
    return errors


class UniqueKeyLoader(yaml.SafeLoader):
    """YAML loader that rejects duplicate mapping keys."""


def _mapping(
    loader: UniqueKeyLoader, node: yaml.MappingNode, deep: bool = False
) -> dict[Any, Any]:
    loader.flatten_mapping(node)
    result: dict[Any, Any] = {}
    for key_node, value_node in node.value:
        key = loader.construct_object(key_node, deep=deep)
        if key in result:
            raise yaml.constructor.ConstructorError(
                "while constructing a mapping",
                node.start_mark,
                f"duplicate key {key!r}",
                key_node.start_mark,
            )
        result[key] = loader.construct_object(value_node, deep=deep)
    return result


UniqueKeyLoader.add_constructor(
    yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, _mapping
)


def action_errors(root: Path) -> list[str]:
    errors: list[str] = []
    workflow_dir = root / ".github/workflows"
    if not workflow_dir.is_dir():
        return [".github/workflows is missing"]
    for path in sorted(workflow_dir.glob("*.y*ml")):
        relative = path.relative_to(root).as_posix()
        try:
            document = yaml.load(
                path.read_text(encoding="utf-8"), Loader=UniqueKeyLoader
            )
        except (OSError, UnicodeError, yaml.YAMLError) as error:
            errors.append(f"{relative}: invalid YAML: {error}")
            continue
        if not isinstance(document, dict):
            errors.append(f"{relative}: workflow root must be a mapping")
            continue

        errors.extend(workflow_errors(document, relative))
    return errors


def workflow_errors(value: Any, relative: str) -> list[str]:
    """Check nested action references and run fields in one workflow value."""
    if isinstance(value, dict):
        return workflow_mapping_errors(value, relative)
    if isinstance(value, list):
        return [error for child in value for error in workflow_errors(child, relative)]
    return []


def workflow_mapping_errors(value: dict[Any, Any], relative: str) -> list[str]:
    """Check action and run fields, then recurse into mapping values."""
    errors = []
    for key, child in value.items():
        errors.extend(workflow_field_errors(key, child, relative))
        errors.extend(workflow_errors(child, relative))
    return errors


def workflow_field_errors(key: Any, child: Any, relative: str) -> list[str]:
    """Check one workflow action or shell-run field."""
    if (
        key == "uses"
        and isinstance(child, str)
        and not child.startswith(("./", "docker://"))
    ):
        revision = child.partition("#")[0].rpartition("@")[2]
        if ACTION_SHA.fullmatch(revision) is None:
            return [f"{relative}: action {child!r} must use a 40-digit commit SHA"]
    if key == "run" and isinstance(child, str):
        return [
            f"{relative}: {error} in workflow run"
            for error in cargo_commands_missing_locked(child)
        ]
    return []


def requirement_errors(root: Path) -> list[str]:
    errors: list[str] = []
    files = sorted(root.glob("scripts/*requirements*.txt"))
    for path in files:
        relative = path.relative_to(root).as_posix()
        errors.extend(
            requirement_file_errors(relative, path.read_text(encoding="utf-8"))
        )
    return errors


def requirement_file_errors(relative: str, contents: str) -> list[str]:
    """Check exact pins and hashes in one pip requirements file."""
    errors: list[str] = []
    pending = ""
    start = 0
    for number, raw in enumerate(contents.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if not pending:
            start = number
        pending += " " + line.removesuffix("\\").strip()
        if line.endswith("\\"):
            continue
        errors.extend(requirement_line_errors(relative, start, pending))
        pending = ""
    if pending:
        errors.append(f"{relative}:{start}: unfinished requirement continuation")
    return errors


def requirement_line_errors(relative: str, start: int, pending: str) -> list[str]:
    """Validate one complete pip requirement expression."""
    if pending.lstrip().startswith("--"):
        return [f"{relative}:{start}: option has no pinned package"]
    package = pending.split("--hash=", 1)[0].strip()
    hashes = re.findall(r"--hash=sha256:[a-fA-F0-9]{64}", pending)
    if PINNED_REQUIREMENT.fullmatch(package) and hashes:
        return []
    return [
        f"{relative}:{start}: requirement must pin an exact version and SHA-256 hash"
    ]


def check(root: Path) -> list[str]:
    return action_errors(root) + requirement_errors(root)


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: check_supply_chain_yaml.py REPOSITORY_ROOT", file=sys.stderr)
        return 2
    root = Path(sys.argv[1]).resolve()
    errors = check(root)
    if errors:
        print("\n".join(f"ERROR: {error}" for error in errors), file=sys.stderr)
        return 1
    print(
        "public supply-chain checks: PASS — workflow actions use commit SHAs; Python requirements are version- and hash-pinned"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
