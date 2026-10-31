"""Both load this file by path, so it stays dependency-free. Each expression is byte-for-byte the
value YAML parses from a workflow's ``runs-on``.
"""

from __future__ import annotations

TRUSTED_REPOSITORY = "AndrejOrsula/blr"

TRUSTED_RUNNER_CONDITION = (
    "${{ github.repository == 'AndrejOrsula/blr' && "
    "github.event.repository.private == true && "
    "(github.event_name == 'push' || github.event_name == 'workflow_dispatch') && "
    "(github.ref == 'refs/heads/main' || github.ref == 'refs/heads/dev') }}"
)
X64_RUNNER = (
    "${{ github.repository == 'AndrejOrsula/blr' && "
    "github.event.repository.private == true && "
    "(github.event_name == 'push' || github.event_name == 'workflow_dispatch') && "
    "(github.ref == 'refs/heads/main' || github.ref == 'refs/heads/dev') && "
    'fromJSON(\'["self-hosted","Linux","X64","ubuntu-latest"]\') '
    "|| fromJSON('[\"ubuntu-24.04\"]') }}"
)
# Portable jobs share both Linux pools; daemon and wheel constraints retain X64.
PORTABLE_RUNNER = X64_RUNNER.replace(
    '["self-hosted","Linux","X64","ubuntu-latest"]', '["self-hosted","Linux"]'
)
# The secretless advisory lane may run on the persistent pool for scheduled
# default-branch audits as well as trusted manual dispatches; it has no push
# trigger. This exception is confined to advisory.yml.
X64_ADVISORY_RUNNER = X64_RUNNER.replace(
    "github.event_name == 'push' || github.event_name == 'workflow_dispatch'",
    "github.event_name == 'workflow_dispatch' || github.event_name == 'schedule'",
)
PORTABLE_ADVISORY_RUNNER = X64_ADVISORY_RUNNER.replace(
    '["self-hosted","Linux","X64","ubuntu-latest"]', '["self-hosted","Linux"]'
)
X64_PINNED_JOBS = frozenset(
    {
        ("docker.yml", "docker"),  # Docker daemon and Buildx; Dockerfile targets amd64.
        ("pre-commit.yml", "pre-commit"),  # The hadolint hook runs Docker.
        ("advisory.yml", "pip-audit"),  # Hashed requirements lack aarch64 wheels.
        ("rust.yml", "cargo"),  # tooling_contract tests need Docker and X11.
        ("rust.yml", "coverage-line"),  # Runs the same tests.
        ("rust.yml", "coverage-branch"),  # Runs the same tests.
    }
)
