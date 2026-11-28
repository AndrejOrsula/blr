#!/usr/bin/env bash
# Negative fixtures for public workflow and Python dependency pin checks.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/.." && pwd -P)"
PYTHON_BIN="${PYO3_PYTHON:-python3}"
exec env -u PYTHONOPTIMIZE "${PYTHON_BIN}" - "${REPO_ROOT}/scripts/check_supply_chain_yaml.py" <<'PY'
from __future__ import annotations

import importlib.util
import sys
import tempfile
from pathlib import Path

parser_path = Path(sys.argv[1]).resolve()
spec = importlib.util.spec_from_file_location("blr_public_supply_chain", parser_path)
assert spec is not None and spec.loader is not None
parser = importlib.util.module_from_spec(spec)
spec.loader.exec_module(parser)

with tempfile.TemporaryDirectory(prefix="blr-supply-chain-fixture-") as temporary:
    root = Path(temporary)
    workflows = root / ".github/workflows"
    workflows.mkdir(parents=True)
    requirements = root / "scripts"
    requirements.mkdir()
    action_sha = "a" * 40
    workflow = workflows / "check.yml"
    workflow.write_text(
        f"name: check\njobs:\n  check:\n    steps:\n"
        f"      - uses: actions/checkout@{action_sha}\n"
        "      - uses: ./local-action\n",
        encoding="utf-8",
    )
    pins = requirements / "example_requirements.txt"
    pins.write_text(
        "example-package==1.2.3 \\" + "\n    --hash=sha256:" + "b" * 64 + "\n",
        encoding="utf-8",
    )
    assert parser.check(root) == [], parser.check(root)

    workflow.write_text(
        "name: check\njobs:\n  check:\n    steps:\n      - uses: actions/checkout@v4\n",
        encoding="utf-8",
    )
    assert any("40-digit commit SHA" in error for error in parser.action_errors(root))

    workflow.write_text(
        "name: check\njobs:\n  check:\n    steps:\n      - run: cargo test\n",
        encoding="utf-8",
    )
    assert any("cargo test" in error and "--locked" in error for error in parser.action_errors(root))

    workflow.write_text("name: first\nname: second\n", encoding="utf-8")
    assert any("duplicate key" in error for error in parser.action_errors(root))

    pins.write_text("example-package>=1.2.3\n", encoding="utf-8")
    assert any("exact version and SHA-256" in error for error in parser.requirement_errors(root))

    assert parser.cargo_commands_missing_locked("cargo test # --locked")
    assert parser.cargo_commands_missing_locked("cargo test -- --locked")
    assert parser.cargo_commands_missing_locked("cargo --color never test")
    assert parser.cargo_commands_missing_locked("cargo --config net.offline=true test")
    assert parser.cargo_commands_missing_locked("cargo -C /tmp test")
    assert parser.cargo_commands_missing_locked("cargo --color=never test")
    assert parser.cargo_commands_missing_locked("cargo --config=net.offline=true test")
    assert parser.cargo_commands_missing_locked("cargo --config net.offline=true test --locked") == []
    assert parser.cargo_commands_missing_locked("cargo --color never test --locked") == []
    assert parser.cargo_commands_missing_locked("cargo --frozen test") == []
    assert parser.cargo_commands_missing_locked("cargo test --frozen") == []
    assert parser.cargo_commands_missing_locked("cargo test -- --frozen")
    assert parser.cargo_commands_missing_locked("echo safe; cargo test # --locked")
    assert parser.cargo_commands_missing_locked("cargo test; echo done; cargo check # --locked")
    assert parser.cargo_commands_missing_locked("if cargo test; then echo done; fi")
    assert parser.cargo_commands_missing_locked("! cargo test")
    assert parser.cargo_commands_missing_locked("time cargo test")
    assert parser.cargo_commands_missing_locked("bash -c 'cargo test # --locked'")
    assert parser.cargo_commands_missing_locked("echo 'cargo test --locked'") == []
    assert parser.cargo_commands_missing_locked("bash -c 'cargo test --locked'") == []
    assert parser.cargo_commands_missing_locked(
        "cargo test \\" + "\n" + '        "--locked"'
    ) == []
    assert parser.cargo_commands_missing_locked(
        "cargo test \\" + "\n" + "        --locked"
    ) == []

errors = parser.check(parser_path.parents[1])
assert not errors, errors
print("public supply-chain adversarial fixtures: PASS")
PY
