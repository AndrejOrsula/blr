#!/usr/bin/env bash
# Keep these fixtures independent of the checked-in workflow layout. A future
# workflow file, YAML spelling, or shell scalar must not create a bypass merely
# because the current files happen to use block mappings and fixed filenames.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PYTHON_BIN="${PYO3_PYTHON:-python3}"
# The fixtures rely on assert statements, which optimisation strips.
exec env -u PYTHONOPTIMIZE "${PYTHON_BIN}" - "${REPO_ROOT}/scripts/check_supply_chain_yaml.py" <<'PY'
from __future__ import annotations

import contextlib
import importlib.util
import io
import os
import subprocess
import sys
import tempfile
from pathlib import Path

if sys.flags.optimize:
    raise SystemExit("supply-chain fixtures need assert statements; run without -O")

parser_path = Path(sys.argv[1]).resolve()
spec = importlib.util.spec_from_file_location("blr_supply_chain_parser", parser_path)
if spec is None or spec.loader is None:
    raise AssertionError(f"cannot load parser at {parser_path}")
parser = importlib.util.module_from_spec(spec)
spec.loader.exec_module(parser)

CHECKOUT = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1"
SETUP_PYTHON = "actions/setup-python@6d4fd22b20465ccc0f7354476588e8df7c9ca0e0 # v7.1.0"
UPLOAD_ARTIFACT = "actions/upload-artifact@0123456789abcdef0123456789abcdef01234567 # v7"
DOWNLOAD_ARTIFACT = "actions/download-artifact@fedcba9876543210fedcba9876543210fedcba98 # v8"
CONFIGURE_PAGES = "actions/configure-pages@abcdef0123456789abcdef0123456789abcdef01 # v6"
UPLOAD_PAGES = "actions/upload-pages-artifact@1234567890abcdef1234567890abcdef12345678 # v5"
DEPLOY_PAGES = "actions/deploy-pages@234567890abcdef1234567890abcdef123456789 # v5"
VALID_WORKFLOW = f"""\
name: fixture
env:
  PYTHON_VERSION: "3.13.15"
jobs:
  check:
    runs-on: ubuntu-24.04
    steps:
      - uses: {CHECKOUT}
        with:
          persist-credentials: false
      - uses: {SETUP_PYTHON}
        with:
          python-version: ${{{{ env.PYTHON_VERSION }}}}
      - run: cargo fmt --all --check
      - run: cargo deny check
      - run: cargo llvm-cov clean --workspace
"""
VALID_PAGES_WORKFLOW = f"""\
name: Pages fixture
on:
  pull_request:
  workflow_dispatch:
    inputs:
      site_mode:
        type: choice
        options:
          - showcase
          - full
        default: showcase
      deploy:
        type: boolean
        default: false
permissions:
  contents: read
jobs:
  build:
    runs-on: ubuntu-24.04
    permissions:
      contents: read
    steps:
      - name: Enforce public manual Pages source
        if: ${{{{ github.event_name == 'workflow_dispatch' }}}}
        env:
          EVENT_NAME: ${{{{ github.event_name }}}}
          REPOSITORY: ${{{{ github.repository }}}}
          REPOSITORY_PRIVATE: ${{{{ github.event.repository.private }}}}
          REF: ${{{{ github.ref }}}}
          WORKFLOW_REF: ${{{{ github.workflow_ref }}}}
          SITE_MODE: ${{{{ inputs.site_mode }}}}
          DEPLOY_REQUESTED: ${{{{ inputs.deploy }}}}
        run: |
          set -euo pipefail
          [[ "${{EVENT_NAME}}" == workflow_dispatch ]] || exit 1
          [[ "${{REPOSITORY}}" == AndrejOrsula/blr ]] || exit 1
          [[ "${{REPOSITORY_PRIVATE}}" == false ]] || exit 1
          [[ "${{REF}}" == refs/heads/main ]] || exit 1
          [[ "${{WORKFLOW_REF}}" == AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main ]] || exit 1
          [[ "${{SITE_MODE}}" == showcase || "${{SITE_MODE}}" == full ]] || exit 1
          [[ "${{DEPLOY_REQUESTED}}" == true || "${{DEPLOY_REQUESTED}}" == false ]] || exit 1
          if [[ "${{SITE_MODE}}" == full && "${{DEPLOY_REQUESTED}}" == true ]]; then exit 1; fi
      - uses: {CHECKOUT}
        with:
          persist-credentials: false
      - name: Select Pages artifact mode
        id: site-mode
        env:
          EVENT_NAME: ${{{{ github.event_name }}}}
          REQUESTED_SITE_MODE: ${{{{ inputs.site_mode }}}}
        run: |
          set -euo pipefail
          requested_site_mode="${{REQUESTED_SITE_MODE:-}}"
          case "${{EVENT_NAME}}" in
            pull_request)
              [[ -z "${{requested_site_mode}}" ]] || {{ echo "pull request must not set a manual Pages mode" >&2; exit 1; }}
              site_mode=full
              ;;
            workflow_dispatch)
              case "${{requested_site_mode}}" in
                showcase|full) site_mode="${{requested_site_mode}}" ;;
                *) echo "manual Pages mode must be showcase or full" >&2; exit 1 ;;
              esac
              ;;
            *)
              echo "unsupported Pages event" >&2
              exit 1
              ;;
          esac
          printf 'mode=%s\\n' "${{site_mode}}" >> "${{GITHUB_OUTPUT}}"
      - name: Build selected Pages artifact
        env:
          SITE_MODE: ${{{{ steps.site-mode.outputs.mode }}}}
        run: |
          set -euo pipefail
          case "${{SITE_MODE}}" in
            showcase) bash scripts/build_docs.sh --showcase-only "$RUNNER_TEMP/blr-pages-site" ;;
            full) bash scripts/build_docs.sh "$RUNNER_TEMP/blr-pages-site" ;;
            *) echo "selected Pages mode is invalid" >&2
              exit 1
              ;;
          esac
          if [[ "${{SITE_MODE}}" == showcase ]]; then
            [[ -s "${{RUNNER_TEMP}}/blr-pages-site/gallery.json" ]] || {{ echo "showcase Pages build is missing gallery.json" >&2
              exit 1
            }}
            [[ -s "${{RUNNER_TEMP}}/blr-pages-site/showcase/index.html" ]] || {{ echo "showcase Pages build is missing the standalone showcase" >&2
              exit 1
            }}
            [[ ! -e "${{RUNNER_TEMP}}/blr-pages-site/blr" && ! -e "${{RUNNER_TEMP}}/blr-pages-site/blr_sys" ]] || {{ echo "showcase Pages build unexpectedly contains Rustdoc" >&2
              exit 1
            }}
            [[ ! -e "${{RUNNER_TEMP}}/blr-pages-site/sources" && ! -e "${{RUNNER_TEMP}}/blr-pages-site/generated-provenance.json" ]] || {{ echo "showcase Pages build unexpectedly contains source material" >&2
              exit 1
            }}
          else
            [[ -s "${{RUNNER_TEMP}}/blr-pages-site/gallery.json" ]] || {{ echo "full Pages build is missing gallery.json" >&2
              exit 1
            }}
            [[ -s "${{RUNNER_TEMP}}/blr-pages-site/showcase/index.html" ]] || {{ echo "full Pages build is missing the standalone showcase" >&2
              exit 1
            }}
            [[ -s "${{RUNNER_TEMP}}/blr-pages-site/blr/index.html" && -s "${{RUNNER_TEMP}}/blr-pages-site/blr_sys/index.html" ]] || {{ echo "full Pages build is missing public Rustdoc" >&2
              exit 1
            }}
            [[ -s "${{RUNNER_TEMP}}/blr-pages-site/sources/procedural_asset.rs" ]] || {{ echo "full Pages build is missing example source" >&2
              exit 1
            }}
          fi
      - uses: {UPLOAD_ARTIFACT}
        if: ${{{{ steps.site-mode.outputs.mode == 'showcase' }}}}
        with:
          name: blr-pages-site
          path: target/site
  deploy:
    needs: build
    if: ${{{{ github.event_name == 'workflow_dispatch' && inputs.site_mode == 'showcase' && inputs.deploy == true }}}}
    runs-on: ubuntu-24.04
    permissions:
      pages: write
      id-token: write
    environment:
      name: github-pages
    steps:
      - name: Enforce trusted Pages deployment
        env:
          EVENT_NAME: ${{{{ github.event_name }}}}
          REPOSITORY: ${{{{ github.repository }}}}
          REPOSITORY_PRIVATE: ${{{{ github.event.repository.private }}}}
          REF: ${{{{ github.ref }}}}
          WORKFLOW_REF: ${{{{ github.workflow_ref }}}}
          SITE_MODE: ${{{{ inputs.site_mode }}}}
          DEPLOY_REQUESTED: ${{{{ inputs.deploy }}}}
        run: |
          set -euo pipefail
          [[ "${{EVENT_NAME}}" == workflow_dispatch ]] || exit 1
          [[ "${{REPOSITORY}}" == AndrejOrsula/blr ]] || exit 1
          [[ "${{REPOSITORY_PRIVATE}}" == false ]] || exit 1
          [[ "${{REF}}" == refs/heads/main ]] || exit 1
          [[ "${{WORKFLOW_REF}}" == AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main ]] || exit 1
          [[ "${{SITE_MODE}}" == showcase ]] || exit 1
          [[ "${{DEPLOY_REQUESTED}}" == true ]] || exit 1
      - uses: {DOWNLOAD_ARTIFACT}
        with:
          name: blr-pages-site
          path: target/site
      - uses: {CONFIGURE_PAGES}
      - uses: {UPLOAD_PAGES}
        with:
          path: target/site
          include-hidden-files: true
      - uses: {DEPLOY_PAGES}
"""
VALID_PRE_COMMIT = """\
repos:
  - repo: local
    hooks: []
"""
VALID_INSTALLER = """\
#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"
PYTHON_BIN="${PYO3_PYTHON:-python3}"
"${PYTHON_BIN}" -m pip install --user \
    --disable-pip-version-check --no-cache-dir \
    --require-hashes --only-binary=:all: \
    --requirement "${REPOSITORY_DIR}/scripts/pre_commit_requirements.txt"
cd "${REPOSITORY_DIR}"
"${PYTHON_BIN}" -m pre_commit install --install-hooks --config "${REPOSITORY_DIR}/.pre-commit-config.yaml"
cd -
"""
VALID_REQUIREMENTS = """\
pre-commit==4.6.0 \\
    --hash=sha256:0000000000000000000000000000000000000000000000000000000000000000
"""
VALID_PARSER_REQUIREMENTS = """\
PyYAML==6.0.3 \\
    --hash=sha256:0000000000000000000000000000000000000000000000000000000000000000
"""
VALID_ADVISORY_REQUIREMENTS = """\
pip-audit==2.10.1 \\
    --hash=sha256:0000000000000000000000000000000000000000000000000000000000000000
"""


def write_fixture(
    root: Path,
    workflow: str | None,
    pre_commit: str = VALID_PRE_COMMIT,
    installer: str = VALID_INSTALLER,
    requirements: str = VALID_REQUIREMENTS,
    parser_requirements: str = VALID_PARSER_REQUIREMENTS,
    advisory_requirements: str = VALID_ADVISORY_REQUIREMENTS,
) -> None:
    workflows = root / ".github" / "workflows"
    workflows.mkdir(parents=True)
    (workflows / "fixed.yml").write_text(VALID_WORKFLOW, encoding="utf-8")
    (workflows / "pages.yml").write_text(VALID_PAGES_WORKFLOW, encoding="utf-8")
    if workflow is not None:
        # Deliberately use a new filename and the .yaml suffix: fixed-file
        # scanners must not be able to ignore a newly added workflow.
        (workflows / "new-bypass.yaml").write_text(workflow, encoding="utf-8")
    (root / ".pre-commit-config.yaml").write_text(pre_commit, encoding="utf-8")
    git_hooks = root / ".git_hooks"
    git_hooks.mkdir()
    (git_hooks / "install.bash").write_text(installer, encoding="utf-8")
    scripts = root / "scripts"
    scripts.mkdir()
    for name in (
        "package_gate.sh",
        "run_live_tests.sh",
        "collect_live_tests.sh",
        "live_runner.lib.sh",
    ):
        (scripts / name).write_text("#!/usr/bin/env bash\n", encoding="utf-8")
    (scripts / "pre_commit_requirements.txt").write_text(
        requirements, encoding="utf-8"
    )
    (scripts / "supply_chain_parser_requirements.txt").write_text(
        parser_requirements, encoding="utf-8"
    )
    (scripts / "advisory_requirements.txt").write_text(
        advisory_requirements, encoding="utf-8"
    )


def evaluate(root: Path) -> tuple[int, list[str]]:
    policy = parser.Policy(root)
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
        status = policy.run()
    return status, policy.errors


def workflow_runner_policy_errors(text: str, workflow_name: str) -> list[str]:
    with tempfile.TemporaryDirectory(prefix="blr-runner-policy-") as temporary:
        root = Path(temporary)
        path = root / ".github" / "workflows" / workflow_name
        path.parent.mkdir(parents=True)
        path.write_text(text, encoding="utf-8")
        policy = parser.Policy(root)
        workflow, _ = policy.load(path)
        assert workflow is not None, policy.errors
        policy.workflow_runner_policy(path, workflow)
        return policy.errors


def runner_policy_errors(
    runs_on: str, workflow_name: str = "rust.yml", job_name: str = "cargo"
) -> list[str]:
    return workflow_runner_policy_errors(
        f"name: fixture\njobs:\n  {job_name}:\n    runs-on: {runs_on}\n", workflow_name
    )


def release_runner_policy_errors(
    candidate_runner: str,
    workflow_name: str = "release.yml",
    guard_runner: str = parser.HOSTED_FALLBACK_RUNNER,
    candidate_steps: str = "[]",
) -> list[str]:
    with tempfile.TemporaryDirectory(prefix="blr-release-runner-policy-") as temporary:
        root = Path(temporary)
        path = root / ".github" / "workflows" / workflow_name
        path.parent.mkdir(parents=True)
        jobs = [
            f"  {name}:\n    runs-on: {guard_runner}\n    steps: []"
            for name in sorted(parser.RELEASE_GUARD_JOBS)
        ]
        jobs.extend(
            f"  {name}:\n    needs: [trusted-ref, source-identity]\n"
            f"    runs-on: {candidate_runner}\n    steps: {candidate_steps}"
            for name in sorted(parser.RELEASE_CANDIDATE_JOBS)
        )
        path.write_text(
            "name: fixture\non:\n  workflow_dispatch: {}\njobs:\n"
            + "\n".join(jobs)
            + "\n",
            encoding="utf-8",
        )
        policy = parser.Policy(root)
        workflow, _ = policy.load(path)
        assert workflow is not None
        policy.workflow_runner_policy(path, workflow)
        return policy.errors


# Both exact forms keep the same guards and hosted fallback. Only jobs with
# architecture or daemon requirements must retain the X64 selector.
portable_runner = parser.HOSTED_FALLBACK_RUNNER.replace(
    '["self-hosted","Linux","X64","ubuntu-latest"]', '["self-hosted","Linux"]'
)
portable_advisory_runner = parser.ADVISORY_RUNNER.replace(
    '["self-hosted","Linux","X64","ubuntu-latest"]', '["self-hosted","Linux"]'
)
runner_error = "must use the exact trusted-hosted runner expression"
for workflow_name in sorted(parser.RUNNER_POLICY_WORKFLOWS):
    approved = (
        (parser.ADVISORY_RUNNER, portable_advisory_runner)
        if workflow_name == "advisory.yml"
        else (parser.HOSTED_FALLBACK_RUNNER, portable_runner)
    )
    for selector in approved:
        assert not any(
            runner_error in error
            for error in runner_policy_errors(selector, workflow_name)
        ), f"{workflow_name}: rejected an approved selector for a non-pinned job"
for workflow_name, job_name in (
    ("docker.yml", "docker"),
    ("pre-commit.yml", "pre-commit"),
    ("advisory.yml", "pip-audit"),
    ("rust.yml", "cargo"),
    ("rust.yml", "coverage-line"),
    ("rust.yml", "coverage-branch"),
):
    x64, portable = (
        (parser.ADVISORY_RUNNER, portable_advisory_runner)
        if workflow_name == "advisory.yml"
        else (parser.HOSTED_FALLBACK_RUNNER, portable_runner)
    )
    # Only runner errors count: a one-job rust.yml fixture also lacks the
    # workflow's cache step, which a separate rule reports.
    assert not [
        error
        for error in runner_policy_errors(x64, workflow_name, job_name)
        if "runner expression" in error
    ], f"{workflow_name}/{job_name}: rejected its X64 selector"
    assert any(
        "must use the X64 trusted-hosted runner expression" in error
        for error in runner_policy_errors(portable, workflow_name, job_name)
    ), f"{workflow_name}/{job_name}: accepted the portable selector"
for workflow_name in sorted(parser.RUNNER_POLICY_WORKFLOWS - {"advisory.yml"}):
    assert any(
        runner_error in error
        for error in runner_policy_errors(portable_advisory_runner, workflow_name)
    ), f"{workflow_name}: accepted the portable advisory exception"
for selector in (portable_runner, portable_advisory_runner):
    assert runner_policy_errors(selector, "new-bypass.yaml"), (
        "portable selector escaped its named workflow policy"
    )
assert any(
    runner_error in error
    for error in runner_policy_errors(
        portable_advisory_runner.replace(" || github.event_name == 'schedule'", ""),
        "advisory.yml",
    )
), "portable advisory runner without schedule admission unexpectedly passed"
release_candidate_error = (
    "release candidate job 'cargo' must use the X64 trusted-hosted runner expression"
)
assert parser.RELEASE_CANDIDATE_RUNNER == parser.HOSTED_FALLBACK_RUNNER
for selector in (parser.HOSTED_FALLBACK_RUNNER, portable_runner):
    assert not release_runner_policy_errors(
        parser.RELEASE_CANDIDATE_RUNNER, guard_runner=selector
    )
for selector in ("ubuntu-24.04", portable_runner, portable_advisory_runner):
    assert any(
        release_candidate_error in error
        for error in release_runner_policy_errors(selector)
    ), f"release candidate accepted a non-X64 selector: {selector}"
assert any(
    runner_error in error
    for error in release_runner_policy_errors(
        parser.RELEASE_CANDIDATE_RUNNER, guard_runner=portable_advisory_runner
    )
), "release guards accepted the portable advisory selector"
for action, pin in (
    ("actions/upload-artifact", "cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2"),
    ("actions/download-artifact", "9000827ccba6bdab643e8b6fd33ac0654aef8333 # v8.0.2"),
):
    assert any(
        f"release workflow must not use {action}" in error
        for error in release_runner_policy_errors(
            parser.RELEASE_CANDIDATE_RUNNER,
            candidate_steps=f"\n      - uses: {action}@{pin}",
        )
    ), f"release workflow accepted an Actions storage handoff through {action}"
for workflow_name, portable in (
    ("web.yml", portable_runner), ("advisory.yml", portable_advisory_runner)
):
    for malformed in (
        portable.replace("ubuntu-24.04", "ubuntu-latest"),
        portable.replace(" && fromJSON", "  && fromJSON"),
        "[self-hosted, Linux]",
    ):
        assert any(
            runner_error in error
            for error in runner_policy_errors(malformed, workflow_name)
        ), f"{workflow_name}: accepted a non-exact portable selector"
print(f"runner selector cases: PASS (both forms, {len(parser.X64_PINNED_JOBS)} X64 pins, advisory confinement)")

current_runner_selector = parser.HOSTED_FALLBACK_RUNNER
assert not any(
    "must use the exact trusted-hosted runner expression" in error
    for error in runner_policy_errors(current_runner_selector)
), "runner policy rejected the current safe fallback"
legacy_colliding_selector = current_runner_selector.replace(
    "ubuntu-24.04", "ubuntu-latest"
)
assert any(
    "must use the exact trusted-hosted runner expression" in error
    for error in runner_policy_errors(legacy_colliding_selector)
), "runner policy accepted the observed ubuntu-latest fallback collision"
assert not runner_policy_errors(parser.ADVISORY_RUNNER, "advisory.yml"), (
    "advisory policy rejected its scheduled default-branch runner"
)
assert any(
    "must use the exact trusted-hosted runner expression" in error
    for error in runner_policy_errors(parser.HOSTED_FALLBACK_RUNNER, "advisory.yml")
), "advisory policy accepted the expression that routes schedule to hosted runners"
for other_workflow in ("rust.yml", "web.yml"):
    assert any(
        "must use the exact trusted-hosted runner expression" in error
        for error in runner_policy_errors(parser.ADVISORY_RUNNER, other_workflow)
    ), f"advisory schedule exception escaped into {other_workflow}"
assert any(
    "must use the exact trusted-hosted runner expression" in error
    for error in runner_policy_errors(
        parser.ADVISORY_RUNNER.replace(" || github.event_name == 'schedule'", ""),
        "advisory.yml",
    )
), "advisory runner without schedule admission unexpectedly passed"
assert not release_runner_policy_errors(
    parser.RELEASE_CANDIDATE_RUNNER
), "release runner policy rejected the X64 candidate route"
assert any(
    release_candidate_error in error
    for error in release_runner_policy_errors("ubuntu-24.04")
), "release runner policy accepted the hosted literal for candidate jobs"
assert any(
    "unapproved persistent runner" in error
    for error in release_runner_policy_errors(
        parser.RELEASE_CANDIDATE_RUNNER, "renamed.yml"
    )
), "a renamed workflow inherited the release runner exception"
assert any(
    "must use the exact trusted-hosted runner expression" in error
    for error in runner_policy_errors("ubuntu-24.04")
), "a recognised workflow lost its exact private-runner selector policy"

# Web jobs share the exact guarded route, including the hosted fallback.
assert not runner_policy_errors(current_runner_selector, "web.yml")
for unsafe_web_runner in (
    "ubuntu-24.04",
    "[self-hosted, Linux, X64, ubuntu-latest]",
    "${{ github.repository == 'AndrejOrsula/blr' && fromJSON('[\"self-hosted\"]') }}",
    legacy_colliding_selector,
):
    assert any(
        "must use the exact trusted-hosted runner expression" in error
        for error in runner_policy_errors(unsafe_web_runner, "web.yml")
    ), f"web.yml accepted an unguarded runner: {unsafe_web_runner}"

# A workflow outside the named runner policies may select only an approved hosted-runner literal.
# Collect every case before failing so one run reports the whole policy surface.
UNRECOGNISED_WORKFLOW = "new-bypass.yaml"
EXPRESSION_RUNNER = "selects its runner with an expression"
LISTED_RUNNER = "not a label list or runner group"
UNAPPROVED_RUNNER = "is not an approved hosted-runner literal"
PERSISTENT_RUNNER = "introduces an unapproved persistent runner"
COLLIDING_RUNNER = "uses the colliding ubuntu-latest runner label"
MISSING_RUNNER = "must declare runs-on"
unrecognised_runner_failures: list[str] = []
for approved_runner in ("ubuntu-24.04", "'ubuntu-24.04'", '"ubuntu-24.04"'):
    errors = runner_policy_errors(approved_runner, UNRECOGNISED_WORKFLOW)
    if errors:
        unrecognised_runner_failures.append(
            f"approved hosted literal {approved_runner} was rejected: {errors}"
        )
unrecognised_runner_cases = [
    (
        "repository-variable JSON expression",
        "name: fixture\njobs:\n  check:\n    runs-on: ${{ fromJSON(vars.RUNNER) }}\n",
        EXPRESSION_RUNNER,
    ),
    (
        "repository-variable expression",
        "name: fixture\njobs:\n  check:\n    runs-on: ${{ vars.RUNNER }}\n",
        EXPRESSION_RUNNER,
    ),
    (
        "dispatch-input expression",
        "name: fixture\njobs:\n  check:\n    runs-on: ${{ inputs.runner }}\n",
        EXPRESSION_RUNNER,
    ),
    (
        "matrix expression",
        "name: fixture\njobs:\n  check:\n"
        "    strategy:\n      matrix:\n        os: [ubuntu-24.04]\n"
        "    runs-on: ${{ matrix.os }}\n",
        EXPRESSION_RUNNER,
    ),
    (
        "expression yielding the approved label",
        "name: fixture\njobs:\n  check:\n    runs-on: ${{ 'ubuntu-24.04' }}\n",
        EXPRESSION_RUNNER,
    ),
    (
        "expression assembling a persistent label",
        "name: fixture\njobs:\n  check:\n"
        "    runs-on: \"${{ format('{0}-{1}', 'self', 'hosted') }}\"\n",
        EXPRESSION_RUNNER,
    ),
    (
        "merge key hiding a runner expression",
        "name: fixture\nx-runner: &runner\n  runs-on: ${{ fromJSON(vars.RUNNER) }}\n"
        "jobs:\n  check:\n    <<: *runner\n    steps: []\n",
        EXPRESSION_RUNNER,
    ),
    (
        "alias hiding a runner expression",
        "name: fixture\nx-runner: &runner ${{ vars.RUNNER }}\n"
        "jobs:\n  check:\n    runs-on: *runner\n",
        EXPRESSION_RUNNER,
    ),
    (
        "single-label list",
        "name: fixture\njobs:\n  check:\n    runs-on: [ubuntu-24.04]\n",
        LISTED_RUNNER,
    ),
    (
        "runner group",
        "name: fixture\njobs:\n  check:\n    runs-on: {group: private-runners}\n",
        LISTED_RUNNER,
    ),
    (
        "runner group with the approved label",
        "name: fixture\njobs:\n  check:\n"
        "    runs-on:\n      group: private-runners\n      labels: ubuntu-24.04\n",
        LISTED_RUNNER,
    ),
    (
        "label list with a case-folded persistent label",
        "name: fixture\njobs:\n  check:\n    runs-on: [ubuntu-24.04, Self-Hosted]\n",
        PERSISTENT_RUNNER,
    ),
    (
        "upper-case persistent label",
        "name: fixture\njobs:\n  check:\n    runs-on: SELF-HOSTED\n",
        PERSISTENT_RUNNER,
    ),
    (
        "trusted private selector outside its workflow",
        f"name: fixture\njobs:\n  check:\n    runs-on: {parser.HOSTED_FALLBACK_RUNNER}\n",
        PERSISTENT_RUNNER,
    ),
    (
        "case-folded colliding label",
        "name: fixture\njobs:\n  check:\n    runs-on: Ubuntu-Latest\n",
        COLLIDING_RUNNER,
    ),
    (
        "custom runner label",
        "name: fixture\njobs:\n  check:\n    runs-on: gpu-runner\n",
        UNAPPROVED_RUNNER,
    ),
    (
        "approved label with different spelling",
        "name: fixture\njobs:\n  check:\n    runs-on: Ubuntu-24.04\n",
        UNAPPROVED_RUNNER,
    ),
    (
        "empty runner",
        "name: fixture\njobs:\n  check:\n    runs-on: ''\n",
        UNAPPROVED_RUNNER,
    ),
    (
        "missing runner",
        "name: fixture\njobs:\n  check:\n    steps: []\n",
        MISSING_RUNNER,
    ),
    (
        "approved first job hiding an expression in the second",
        "name: fixture\njobs:\n  first:\n    runs-on: ubuntu-24.04\n"
        "  second:\n    runs-on: ${{ vars.RUNNER }}\n",
        EXPRESSION_RUNNER,
    ),
]
for label, workflow_text, expected in unrecognised_runner_cases:
    errors = workflow_runner_policy_errors(workflow_text, UNRECOGNISED_WORKFLOW)
    if not any(expected in error for error in errors):
        unrecognised_runner_failures.append(
            f"{label}: expected {expected!r}, got {errors}"
        )
if unrecognised_runner_failures:
    raise AssertionError(
        "unrecognised workflow runner policy:\n"
        + "\n".join(unrecognised_runner_failures)
    )


def accepted(
    label: str,
    workflow: str | None = None,
    installer: str = VALID_INSTALLER,
    requirements: str = VALID_REQUIREMENTS,
    parser_requirements: str = VALID_PARSER_REQUIREMENTS,
) -> None:
    with tempfile.TemporaryDirectory(prefix="blr-supply-chain-") as temporary:
        root = Path(temporary)
        write_fixture(
            root,
            workflow,
            installer=installer,
            requirements=requirements,
            parser_requirements=parser_requirements,
        )
        status, errors = evaluate(root)
        if status != 0:
            raise AssertionError(f"{label}: valid fixture rejected: {errors}")


def rejected(
    label: str,
    workflow: str | None = None,
    pre_commit: str = VALID_PRE_COMMIT,
    installer: str = VALID_INSTALLER,
    requirements: str = VALID_REQUIREMENTS,
    parser_requirements: str = VALID_PARSER_REQUIREMENTS,
    advisory_requirements: str = VALID_ADVISORY_REQUIREMENTS,
    *,
    expect: tuple[str, ...],
) -> None:
    with tempfile.TemporaryDirectory(prefix="blr-supply-chain-") as temporary:
        root = Path(temporary)
        write_fixture(
            root,
            workflow,
            pre_commit,
            installer,
            requirements,
            parser_requirements,
            advisory_requirements,
        )
        status, errors = evaluate(root)
        if status == 0:
            raise AssertionError(f"{label}: adversarial fixture accepted")
        # Most adversarial workflows omit runs-on to stay focused on another
        # rule. A rejection caused only by that omission would leave the rule
        # under test unexercised, so require at least one other violation.
        if all(MISSING_RUNNER in error for error in errors):
            raise AssertionError(
                f"{label}: rejected only for a missing runs-on: {errors}"
            )
        require_diagnostics(label, errors, expect)


def require_diagnostics(label: str, errors: list[str], expect: tuple[str, ...]) -> None:
    # Each case names the rule-specific diagnostics it exists to provoke, so a fixture
    # that starts failing for an unrelated reason cannot pass. Extra errors are allowed.
    if not expect:
        raise AssertionError(f"{label}: names no expected diagnostic")
    missing = [diagnostic for diagnostic in expect if diagnostic not in errors]
    if missing:
        raise AssertionError(f"{label}: missing expected diagnostics {missing}; got {errors}")


def rejected_missing_file(label: str, relative: str, *, expect: tuple[str, ...]) -> None:
    with tempfile.TemporaryDirectory(prefix="blr-supply-chain-") as temporary:
        root = Path(temporary)
        write_fixture(root, None)
        (root / relative).unlink()
        status, errors = evaluate(root)
        if status == 0:
            raise AssertionError(f"{label}: missing file accepted")
        require_diagnostics(label, errors, expect)


rejected_missing_file("missing local pre-commit installer", ".git_hooks/install.bash",
    expect=(
        ".git_hooks/install.bash: pinned pre-commit installer is missing",
    ),
)
rejected_missing_file(
    "missing local pre-commit requirements", "scripts/pre_commit_requirements.txt",
    expect=(
        "scripts/pre_commit_requirements.txt: pinned pre-commit requirements are missing",
    ),
)
rejected_missing_file(
    "missing supply-chain parser requirements",
    "scripts/supply_chain_parser_requirements.txt",
    expect=(
        "scripts/supply_chain_parser_requirements.txt: pinned parser requirements are missing",
    ),
)
rejected_missing_file(
    "missing advisory auditor requirements", "scripts/advisory_requirements.txt",
    expect=(
        "scripts/advisory_requirements.txt: pinned advisory auditor requirements are missing",
    ),
)


accepted("ordinary baseline")
rejected(
    "parser wheel hash is 63 hexadecimal characters",
    parser_requirements=VALID_PARSER_REQUIREMENTS.replace("0" * 64, "0" * 63),
    expect=(
        "scripts/supply_chain_parser_requirements.txt:1: requirement 'PyYAML' must use only lowercase SHA-256 wheel hashes",
    ),
)
rejected(
    "parser wheel hash is 65 hexadecimal characters",
    parser_requirements=VALID_PARSER_REQUIREMENTS.replace("0" * 64, "0" * 65),
    expect=(
        "scripts/supply_chain_parser_requirements.txt:1: requirement 'PyYAML' must use only lowercase SHA-256 wheel hashes",
    ),
)
rejected(
    "parser requirement appears only in a comment",
    parser_requirements="# PyYAML==6.0.3 --hash=sha256:" + "0" * 64 + "\n",
    expect=(
        "scripts/supply_chain_parser_requirements.txt: supply-chain parser requirements must contain exactly one PyYAML==... record",
    ),
)
rejected(
    "parser requirement is unhashed",
    parser_requirements="PyYAML==6.0.3\n",
    expect=(
        "scripts/supply_chain_parser_requirements.txt:1: every supply-chain parser requirement must pin a package version and wheel hash",
        "scripts/supply_chain_parser_requirements.txt: supply-chain parser requirements must contain exactly one PyYAML==... record",
    ),
)
rejected(
    "parser requirement is unpinned",
    parser_requirements="PyYAML>=6.0.3 --hash=sha256:" + "0" * 64 + "\n",
    expect=(
        "scripts/supply_chain_parser_requirements.txt:1: every supply-chain parser requirement must pin a package version and wheel hash",
        "scripts/supply_chain_parser_requirements.txt: supply-chain parser requirements must contain exactly one PyYAML==... record",
    ),
)
rejected(
    "parser requirement is duplicated",
    parser_requirements=VALID_PARSER_REQUIREMENTS * 2,
    expect=(
        "scripts/supply_chain_parser_requirements.txt:3: duplicate requirement 'PyYAML'",
        "scripts/supply_chain_parser_requirements.txt: supply-chain parser requirements must contain exactly one PyYAML==... record",
    ),
)
rejected(
    "advisory auditor requirement is unhashed",
    advisory_requirements="pip-audit==2.10.1\n",
    expect=(
        "scripts/advisory_requirements.txt:1: every advisory auditor requirement must pin a package version and wheel hash",
        "scripts/advisory_requirements.txt: advisory auditor requirements must contain exactly one pip-audit==... record",
    ),
)
rejected(
    "advisory auditor requirements omit pip-audit",
    advisory_requirements=VALID_PARSER_REQUIREMENTS,
    expect=(
        "scripts/advisory_requirements.txt: advisory auditor requirements must contain exactly one pip-audit==... record",
    ),
)
rejected(
    "new workflow uses the observed colliding ubuntu-latest label",
    """\
jobs:
  check:
    runs-on: ubuntu-latest
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml:2: job 'check' uses the colliding ubuntu-latest runner label",
    ),
)
rejected(
    "new workflow selects its runner from a repository variable",
    """\
jobs:
  check:
    runs-on: ${{ fromJSON(vars.RUNNER) }}
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml:2: job 'check' selects its runner with an expression; use an approved hosted-runner literal (ubuntu-24.04)",
    ),
)
accepted(
    "global Cargo lock flag",
    """\
jobs:
  check:
    runs-on: ubuntu-24.04
    steps:
      - run: cargo --locked test --workspace
""",
)
accepted(
    "quoted Cargo prose",
    """\
jobs:
  check:
    runs-on: ubuntu-24.04
    steps:
      - run: echo 'cargo test'
""",
)
accepted(
    "single-quoted literal after double-quoted Cargo argument",
    """\
jobs:
  check:
    runs-on: ubuntu-24.04
    steps:
      - run: cargo test --locked "gltf_export_path" -- --skip '`literal`'
""",
)
rejected(
    "opaque Cargo text piped into a shell",
    """\
jobs:
  check:
    steps:
      - run: echo 'cargo test' | bash
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: opaque shell pipeline is not reviewed",
    ),
)
rejected(
    "shell variable containing a complete Cargo command",
    """\
jobs:
  check:
    steps:
      - run: x="cargo test"; $x
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
    ),
)
rejected(
    "quoted full-command expansion",
    """\
jobs:
  check:
    steps:
      - run: x="cargo test --locked"; "$x"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
    ),
)
rejected(
    "braced quoted full-command expansion",
    """\
jobs:
  check:
    steps:
      - run: x='cargo test --locked'; "${x}"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
    ),
)
rejected(
    "unbound quoted full-command expansion",
    """\
jobs:
  check:
    steps:
      - run: "$CARGO_COMMAND"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
    ),
)
rejected(
    "locked shell variable",
    """\
jobs:
  check:
    steps:
      - run: CARGO=cargo; \"$CARGO\" test --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
    ),
)
rejected(
    "locked env and command variable",
    """\
jobs:
  check:
    steps:
      - run: env CARGO=cargo command \"$CARGO\" test --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo command test is not reviewed",
    ),
)
accepted(
    "locked shell alias",
    """\
jobs:
  check:
    runs-on: ubuntu-24.04
    steps:
      - run: alias c=cargo; c test --locked
""",
)
rejected(
    "locked quoted flow variable",
    """\
jobs: {check: {steps: [{run: \"CARGO=cargo; $CARGO test --locked\"}]}}
""",
    expect=(
        ".github/workflows/new-bypass.yaml:1: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:1: dynamic shell expansion cannot select a Cargo executable",
    ),
)
accepted(
    "locked command substitution",
    """\
jobs:
  check:
    runs-on: ubuntu-24.04
    steps:
      - run: echo \"$(cargo test --locked)\"
""",
)
rejected(
    "unlocked shell variable",
    """\
jobs:
  check:
    steps:
      - run: CARGO=cargo; \"$CARGO\" test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "unlocked shell variable after Cargo options",
    """\
jobs:
  check:
    steps:
      - run: CARGO=cargo; "$CARGO" --color never test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "shell comments cannot provide Cargo lock",
    """\
jobs:
  check:
    steps:
      - run: CARGO=cargo; $CARGO test # --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "unlocked env variable",
    """\
jobs:
  check:
    steps:
      - run: env CARGO=cargo $CARGO test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "unlocked command builtin variable",
    """\
jobs:
  check:
    steps:
      - run: command $CARGO test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "unlocked command alias",
    """\
jobs:
  check:
    steps:
      - run: alias c=cargo; c test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo alias test command lacks --locked",
    ),
)
rejected(
    "unlocked shell function alias",
    """\
jobs:
  check:
    steps:
      - run: |
          cargo_cmd() { cargo \"$@\"; }
          cargo_cmd test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: unreviewed shell parameter expansion near Cargo",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo subcommand is not reviewed",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo subcommand is not reviewed",
        ".github/workflows/new-bypass.yaml:5: dynamic Cargo alias test command lacks --locked",
    ),
)
rejected(
    "unlocked quoted variable",
    """\
jobs:
  check:
    steps:
      - run: '\"${CARGO}\" test'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:4: dynamic shell expansion cannot select a Cargo executable",
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "unlocked flow variable",
    """\
jobs: {check: {steps: [{run: \"CARGO=cargo; $CARGO test\"}]}}
""",
    expect=(
        ".github/workflows/new-bypass.yaml:1: dynamic Cargo command test is not reviewed",
        ".github/workflows/new-bypass.yaml:1: dynamic shell expansion cannot select a Cargo executable",
        ".github/workflows/new-bypass.yaml:1: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "unlocked command substitution variable",
    """\
jobs:
  check:
    steps:
      - run: echo \"$($CARGO test)\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: dynamic Cargo variable test command lacks --locked",
    ),
)
rejected(
    "wrapper comments cannot provide Cargo lock",
    """\
jobs:
  check:
    steps:
      - run: bash -c 'cargo test # --locked'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: opaque shell -c execution is not reviewed",
        ".github/workflows/new-bypass.yaml:4: Cargo command in a shell wrapper/substitution lacks --locked",
    ),
)
rejected(
    "coverage cleanup must be workspace-scoped and unlocked",
    """
jobs:
  check:
    steps:
      - run: cargo llvm-cov clean --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: cargo llvm-cov clean must be exactly workspace-scoped and unlocked",
    ),
)
rejected(
    "eval hides an unlocked resolver",
    """
jobs:
  check:
    steps:
      - run: eval \"cargo test\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: eval is forbidden around resolver-backed Cargo",
    ),
)
rejected(
    "eval cannot bless a resolver with a visible lock",
    """
jobs:
  check:
    steps:
      - run: eval \"cargo test --locked\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: eval is forbidden around resolver-backed Cargo",
    ),
)
rejected(
    "nested command substitution",
    """
jobs:
  check:
    steps:
      - run: echo \"$(echo \\\"$(printf '%s' 'cargo test --locked')\\\")\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo in command substitution is not a reviewed static invocation",
    ),
)
rejected(
    "printf-generated Cargo source",
    """
jobs:
  check:
    steps:
      - run: printf 'cargo test --locked' | bash
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque shell pipeline is not reviewed",
        ".github/workflows/new-bypass.yaml:5: printf-generated Cargo command is not reviewed",
    ),
)
rejected(
    "dynamic Cargo arguments",
    """
jobs:
  check:
    steps:
      - run: cargo test --locked \"$CARGO_ARGS\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: dynamic arguments for cargo test are not reviewed",
    ),
)
rejected(
    "dynamic command substitution argument",
    """
jobs:
  check:
    steps:
      - run: cargo test --locked \"$(printf test)\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: dynamic command substitution attached to resolver-backed Cargo is not reviewed",
    ),
)
rejected(
    "dynamic process substitution argument",
    """
jobs:
  check:
    steps:
      - run: cargo test --locked <(printf test)
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: dynamic process substitution attached to resolver-backed Cargo is not reviewed",
    ),
)
rejected(
    "dynamic backtick argument",
    """
jobs:
  check:
    steps:
      - run: cargo test --locked `printf test`
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: dynamic backtick substitution attached to resolver-backed Cargo is not reviewed",
    ),
)
rejected(
    "Cargo adjacent to IFS expansion",
    """
jobs:
  check:
    steps:
      - run: cargo${IFS}test --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo executable cannot be adjacent to a shell expansion",
    ),
)
rejected(
    "Cargo preceded by IFS expansion",
    """
jobs:
  check:
    steps:
      - run: ${IFS}cargo test --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo executable cannot be adjacent to a shell expansion",
    ),
)
rejected(
    "command substitution resolves Cargo executable",
    """
jobs:
  check:
    steps:
      - run: $(type -P cargo) test --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo executable cannot be selected by a command substitution",
    ),
)
rejected(
    "command builtin resolves Cargo executable",
    """
jobs:
  check:
    steps:
      - run: $(command -v cargo) test --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo executable cannot be selected by a command substitution",
    ),
)
rejected(
    "dynamic Cargo subcommand",
    """
jobs:
  check:
    steps:
      - run: cargo \"$CARGO_SUBCOMMAND\" --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: dynamic Cargo subcommand is not reviewed",
        ".github/workflows/new-bypass.yaml:5: dynamic Cargo subcommand is not reviewed",
    ),
)
rejected(
    "Cargo array resolver",
    """
jobs:
  check:
    steps:
      - run: command=(cargo test --locked); \"${command[@]}\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo executable or resolver cannot be constructed through a shell array",
        ".github/workflows/new-bypass.yaml:5: dynamic shell expansion cannot select a Cargo executable",
    ),
)
rejected(
    "Cargo process substitution",
    """
jobs:
  check:
    steps:
      - run: cargo test --locked <(printf cargo)
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo in process substitution is not a reviewed static invocation",
        ".github/workflows/new-bypass.yaml:5: dynamic process substitution attached to resolver-backed Cargo is not reviewed",
    ),
)
rejected(
    "continued Cargo command",
    """
jobs:
  check:
    steps:
      - run: |-
          cargo \\
            test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: cargo test command lacks --locked",
    ),
)
rejected(
    "passthrough lock is not a Cargo lock",
    """
jobs:
  check:
    steps:
      - run: cargo test -- --locked
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: cargo test command lacks --locked",
    ),
)
rejected(
    "wrapped passthrough lock is not a Cargo lock",
    """
jobs:
  check:
    steps:
      - run: bash -c 'cargo test -- --locked'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque shell -c execution is not reviewed",
        ".github/workflows/new-bypass.yaml:5: Cargo command in a shell wrapper/substitution lacks --locked",
    ),
)

# Pre-commit executable entries are checked independently of repository and ID.
rejected(
    "local unknown hook entry",
    """
jobs:
  check:
    steps: []
""",
    pre_commit="""\
repos:
  - repo: local
    hooks:
      - id: custom-local
        name: custom local Cargo hook
        entry: cargo test
        language: system
""",
    expect=(
        ".pre-commit-config.yaml:6: cargo test command lacks --locked",
    ),
)
rejected(
    "unknown external hook entry",
    """
jobs:
  check:
    steps: []
""",
    pre_commit="""\
repos:
  - repo: https://github.com/example/hooks
    rev: 0123456789abcdef0123456789abcdef01234567 # v1.0.0
    hooks:
      - id: custom-external
        entry: cargo test
        language: system
""",
    expect=(
        ".pre-commit-config.yaml:6: cargo test command lacks --locked",
    ),
)
rejected(
    "entry and args split Cargo command",
    """
jobs:
  check:
    steps: []
""",
    pre_commit="""\
repos:
  - repo: local
    hooks:
      - id: custom-split
        entry: cargo
        args: [test]
        language: system
""",
    expect=(
        ".pre-commit-config.yaml:5: cargo test command lacks --locked",
    ),
)

# Trust boundaries are semantic workflow properties, not filename/text conventions.
rejected(
    "forbidden pull_request_target",
    """
on:
  pull_request_target:
permissions:
  contents: read
jobs:
  check:
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml: pull_request_target is forbidden",
    ),
)
rejected(
    "secret in untrusted pull request workflow",
    """
on:
  pull_request:
permissions:
  contents: read
env:
  TOKEN: ${{ secrets.TOKEN }}
jobs:
  check:
    steps: []
    """,
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "GH_PAT in untrusted generator checkout",
    """
on:
  pull_request:
permissions:
  contents: read
jobs:
  check:
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          repository: AndrejOrsula/pyo3_bindgen
          ref: 7c748b39d4d927ea56dad3be20859297df0c23ba
          token: ${{ secrets.GH_PAT }}
          persist-credentials: false
""",
    expect=(
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "bracket-quoted secret in untrusted pull request workflow",
    """
on:
  pull_request:
permissions:
  contents: read
env:
  TOKEN: ${{ secrets["TOKEN"] }}
jobs:
  check:
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "single-quoted bracket secret in untrusted pull request workflow",
    """
on:
  pull_request:
permissions:
  contents: read
env:
  TOKEN: ${{ secrets['TOKEN'] }}
jobs:
  check:
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "whole secrets context in untrusted pull request workflow",
    """
on:
  pull_request:
permissions:
  contents: read
env:
  ALL_SECRETS: ${{ toJSON(secrets) }}
jobs:
  check:
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "dynamic bracket secret in untrusted pull request workflow",
    """
on:
  pull_request:
permissions:
  contents: read
env:
  TOKEN: ${{ secrets[format('TOKEN')] }}
jobs:
  check:
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "inherited secrets in untrusted workflow",
    """
on:
  pull_request:
permissions:
  contents: read
jobs:
  call:
    secrets: inherit
""",
    expect=(
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
accepted(
    "trusted whole and dynamic secret references",
    """
on:
  push:
    branches: [main, dev]
  schedule:
    - cron: "41 4 * * 1"
  workflow_dispatch:
permissions:
  contents: read
jobs:
  drift:
    runs-on: ubuntu-24.04
    steps:
      - name: Enforce trusted drift ref
        run: |
          case "${GITHUB_EVENT_NAME}" in push|workflow_dispatch|schedule) ;; *) exit 1 ;; esac
          case "${GITHUB_REF}" in refs/heads/main|refs/heads/dev) ;; *) exit 1 ;; esac
      - name: Use credentials
        env:
          ALL_SECRETS: ${{ toJSON(secrets) }}
          TOKEN: ${{ secrets[format('TOKEN')] }}
        run: "true"
""",
)
rejected(
    "trusted secret in workflow-level env",
    """
on:
  push:
    branches: [main, dev]
  schedule:
    - cron: "41 4 * * 1"
  workflow_dispatch:
permissions:
  contents: read
env:
  TOKEN: ${{ secrets.TOKEN }}
jobs:
  drift:
    runs-on: ubuntu-24.04
    steps:
      - name: Enforce trusted drift ref
        run: |
          case "${GITHUB_EVENT_NAME}" in push|workflow_dispatch|schedule) ;; *) exit 1 ;; esac
          case "${GITHUB_REF}" in refs/heads/main|refs/heads/dev) ;; *) exit 1 ;; esac
""",
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
    ),
)
rejected(
    "trusted branch secrets on a pull-request event",
    """
on:
  push:
    branches: [main, dev]
  pull_request:
  workflow_dispatch:
permissions:
  contents: read
env:
  TOKEN: ${{ secrets.TOKEN }}
jobs:
  drift:
    runs-on: ubuntu-24.04
    steps:
      - name: Enforce trusted drift ref
        run: |
          case "${GITHUB_EVENT_NAME}" in push|workflow_dispatch|schedule) ;; *) exit 1 ;; esac
          case "${GITHUB_REF}" in refs/heads/main|refs/heads/dev) ;; *) exit 1 ;; esac
""",
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "secret without trusted branch guard",
    """
on:
  push:
    branches: [main, dev]
permissions:
  contents: read
env:
  TOKEN: ${{ secrets.TOKEN }}
jobs:
  check:
    steps: []
""",
    expect=(
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: credential workflow needs guard job 'drift'",
    ),
)
rejected(
    "trusted branch guard skipped by a job-level condition",
    """
on:
  push:
    branches: [main, dev]
  workflow_dispatch:
permissions:
  contents: read
env:
  TOKEN: ${{ secrets.TOKEN }}
jobs:
  drift:
    if: ${{ github.ref == 'refs/heads/main' }}
    runs-on: ubuntu-latest
    steps:
      - name: Enforce trusted drift ref
        run: |
          case "${GITHUB_EVENT_NAME}" in push|workflow_dispatch|schedule) ;; *) exit 1 ;; esac
          case "${GITHUB_REF}" in refs/heads/main|refs/heads/dev) ;; *) exit 1 ;; esac
""",
    expect=(
        ".github/workflows/new-bypass.yaml:11: job 'drift' uses the colliding ubuntu-latest runner label",
        ".github/workflows/new-bypass.yaml: workflow env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: guard job 'drift' must not use a job-level if condition",
    ),
)


def rejected_for(label: str, workflow: str, needle: str) -> None:
    assert workflow != VALID_PAGES_WORKFLOW, f"{label}: mutation did not apply"
    with tempfile.TemporaryDirectory(prefix="blr-supply-chain-") as temporary:
        root = Path(temporary)
        write_fixture(root, workflow)
        status, errors = evaluate(root)
        if status == 0 or not any(needle in error for error in errors):
            raise AssertionError(f"{label}: expected {needle!r}, got {errors!r}")


PAGES_UPLOAD_WITH = "        with:\n          path: target/site\n          include-hidden-files: true\n"
DOWNLOAD_WITH = f"      - uses: {DOWNLOAD_ARTIFACT}\n        with:\n"
UPLOAD_WITH = "        with:\n          name: blr-pages-site\n          path: target/site\n  deploy:"
for anchor in (PAGES_UPLOAD_WITH, DOWNLOAD_WITH, UPLOAD_WITH):
    assert VALID_PAGES_WORKFLOW.count(anchor) == 1, anchor
# GitHub Actions supports anchors and aliases but not YAML merge keys; the
# merged mapping below constructs the same data as the valid workflow.
rejected_for(
    "workflow merge key",
    VALID_PAGES_WORKFLOW.replace(
        PAGES_UPLOAD_WITH,
        "        with:\n          <<: {path: target/site}\n          include-hidden-files: true\n",
    ),
    "YAML merge key",
)
rejected_for(
    "Pages upload drops hidden files",
    VALID_PAGES_WORKFLOW.replace(PAGES_UPLOAD_WITH, "        with:\n          path: target/site\n"),
    "include-hidden-files: true",
)
rejected_for(
    "Pages upload disables hidden files",
    VALID_PAGES_WORKFLOW.replace(
        PAGES_UPLOAD_WITH,
        "        with:\n          path: target/site\n          include-hidden-files: false\n",
    ),
    "include-hidden-files: true",
)
for value in ("warn", "ignore", "info", "${{ inputs.digest }}"):
    rejected_for(
        f"artifact download downgrades digest mismatch to {value}",
        VALID_PAGES_WORKFLOW.replace(
            DOWNLOAD_WITH, DOWNLOAD_WITH + f"          digest-mismatch: {value}\n"
        ),
        "input digest-mismatch must keep its fail-closed value",
    )
rejected_for(
    "artifact download skips ZIP extraction",
    VALID_PAGES_WORKFLOW.replace(DOWNLOAD_WITH, DOWNLOAD_WITH + "          skip-decompress: true\n"),
    "input skip-decompress must keep its fail-closed value",
)
rejected_for(
    "artifact upload bypasses the ZIP archive",
    VALID_PAGES_WORKFLOW.replace(
        UPLOAD_WITH,
        "        with:\n          name: blr-pages-site\n          path: target/site\n          archive: false\n  deploy:",
    ),
    "input archive must keep its fail-closed value",
)
explicit_defaults = VALID_PAGES_WORKFLOW.replace(
    DOWNLOAD_WITH,
    DOWNLOAD_WITH + "          digest-mismatch: error\n          skip-decompress: false\n",
).replace(
    UPLOAD_WITH,
    "        with:\n          name: blr-pages-site\n          path: target/site\n          archive: true\n  deploy:",
)
assert explicit_defaults.count("digest-mismatch: error") == 1
assert explicit_defaults.count("archive: true") == 1
accepted("explicit fail-closed artifact defaults", explicit_defaults)
SETUP_NODE = "actions/setup-node@3456789abcdef0123456789abcdef0123456789a # v7"
NODE_CACHE_OFF = "          package-manager-cache: false\n"
node_workflow = VALID_WORKFLOW + (
    f"      - uses: {SETUP_NODE}\n        with:\n          node-version: 26.13.1\n"
    + NODE_CACHE_OFF
)
accepted("setup-node with the npm cache disabled", node_workflow)
rejected_for(
    "setup-node keeps automatic npm caching",
    node_workflow.replace(NODE_CACHE_OFF, ""),
    "actions/setup-node must set package-manager-cache: false",
)
for value in ("true", "${{ inputs.cache }}"):
    rejected_for(
        f"setup-node enables npm caching with {value}",
        node_workflow.replace(NODE_CACHE_OFF, f"          package-manager-cache: {value}\n"),
        "input package-manager-cache must keep its fail-closed value",
    )

rejected(
    "Pages workflow has an unsafe trigger",
    VALID_PAGES_WORKFLOW.replace("  pull_request:\n", "  push:\n"),
    expect=(
        ".github/workflows/new-bypass.yaml: Pages workflow must allow exactly pull_request and workflow_dispatch",
    ),
)
rejected(
    "Pages workflow exposes a PR secret",
    VALID_PAGES_WORKFLOW.replace(
        "    permissions:\n      contents: read\n    steps:",
        "    permissions:\n      contents: read\n    env:\n      TOKEN: ${{ secrets.TOKEN }}\n    steps:",
        1,
    ),
    expect=(
        ".github/workflows/new-bypass.yaml: Pages workflow must not reference secrets",
        ".github/workflows/new-bypass.yaml: job 'build' env holds a secret; keep credentials step-scoped",
        ".github/workflows/new-bypass.yaml: untrusted workflow must not reference secrets",
    ),
)
rejected(
    "Pages workflow escalates deploy permissions",
    VALID_PAGES_WORKFLOW.replace("      pages: write", "      contents: write"),
    expect=(
        ".github/workflows/new-bypass.yaml:120: Pages deploy permissions must be exactly pages/id-token: write",
    ),
)
rejected(
    "Pages workflow deploys on a self-hosted runner",
    VALID_PAGES_WORKFLOW.replace(
        "  deploy:\n    needs: build\n    if: ${{ github.event_name == 'workflow_dispatch' && inputs.site_mode == 'showcase' && inputs.deploy == true }}\n    runs-on: ubuntu-24.04",
        "  deploy:\n    needs: build\n    if: ${{ github.event_name == 'workflow_dispatch' && inputs.site_mode == 'showcase' && inputs.deploy == true }}\n    runs-on: self-hosted",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:115: job 'deploy' introduces an unapproved persistent runner",
        ".github/workflows/new-bypass.yaml:116: Pages job 'deploy' must use hosted ubuntu-24.04",
    ),
)
rejected(
    "Pages workflow uses the ambiguous ubuntu-latest runner label",
    VALID_PAGES_WORKFLOW.replace("runs-on: ubuntu-24.04", "runs-on: ubuntu-latest"),
    expect=(
        ".github/workflows/new-bypass.yaml:18: job 'build' uses the colliding ubuntu-latest runner label",
        ".github/workflows/new-bypass.yaml:115: job 'deploy' uses the colliding ubuntu-latest runner label",
        ".github/workflows/new-bypass.yaml:19: Pages job 'build' must use hosted ubuntu-24.04",
        ".github/workflows/new-bypass.yaml:116: Pages job 'deploy' must use hosted ubuntu-24.04",
    ),
)
rejected(
    "Pages workflow skips the build dependency",
    VALID_PAGES_WORKFLOW.replace("    needs: build", "    needs: docs"),
    expect=(
        ".github/workflows/new-bypass.yaml:116: Pages deploy must need build",
    ),
)
rejected(
    "Pages workflow runs an action before its guard",
    VALID_PAGES_WORKFLOW.replace(
        "      - name: Enforce trusted Pages deployment",
        f"      - uses: {DOWNLOAD_ARTIFACT}\n      - name: Enforce trusted Pages deployment",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must run before any action",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard needs executable run text",
    ),
)
rejected(
    "Pages workflow guard accepts the wrong repository",
    VALID_PAGES_WORKFLOW.replace("AndrejOrsula/blr", "attacker/blr"),
    expect=(
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check REPOSITORY against AndrejOrsula/blr",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check WORKFLOW_REF against AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check REPOSITORY against AndrejOrsula/blr",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check WORKFLOW_REF against AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
    ),
)
rejected(
    "Pages workflow guard accepts a non-public repository",
    VALID_PAGES_WORKFLOW.replace('[[ "${REPOSITORY_PRIVATE}" == false ]] || exit 1', "# public check removed"),
    expect=(
        ".github/workflows/new-bypass.yaml:23: Pages build guard must bind GITHUB_REPOSITORY_PRIVATE from ${{ github.event.repository.private }}",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must bind INPUTS_SITE_MODE from ${{ inputs.site_mode }}",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must bind INPUTS_DEPLOY from ${{ inputs.deploy }}",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check EVENT_NAME against workflow_dispatch",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check REPOSITORY against AndrejOrsula/blr",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check REPOSITORY_PRIVATE against false",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check REF against refs/heads/main",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check WORKFLOW_REF against AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check DEPLOY_REQUESTED against true",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must allow only showcase and full modes",
        ".github/workflows/new-bypass.yaml:23: Pages build guard must reject full-mode deployment before checkout",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must bind GITHUB_REPOSITORY_PRIVATE from ${{ github.event.repository.private }}",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must bind INPUTS_DEPLOY from ${{ inputs.deploy }}",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must bind INPUTS_SITE_MODE from ${{ inputs.site_mode }}",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check EVENT_NAME against workflow_dispatch",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check REPOSITORY against AndrejOrsula/blr",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check REPOSITORY_PRIVATE against false",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check REF against refs/heads/main",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check WORKFLOW_REF against AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check DEPLOY_REQUESTED against true",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check SITE_MODE against showcase",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must require showcase mode",
    ),
)
rejected(
    "Pages workflow build guard is skippable on manual dispatch",
    VALID_PAGES_WORKFLOW.replace(
        "if: ${{ github.event_name == 'workflow_dispatch' }}",
        "if: ${{ github.event_name != 'workflow_dispatch' }}",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:23: Pages build guard must run for manual dispatch",
    ),
)
rejected(
    "Pages workflow deploy input defaults to enabled",
    VALID_PAGES_WORKFLOW.replace("        default: false", "        default: true"),
    expect=(
        ".github/workflows/new-bypass.yaml:13: Pages deploy input must default to false",
    ),
)
rejected(
    "Pages workflow deploy condition ignores explicit input",
    VALID_PAGES_WORKFLOW.replace(
        "if: ${{ github.event_name == 'workflow_dispatch' && inputs.site_mode == 'showcase' && inputs.deploy == true }}",
        "if: ${{ github.event_name == 'workflow_dispatch' }}",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:116: Pages deploy must require manual showcase mode with inputs.deploy == true",
    ),
)
rejected(
    "Pages workflow deploy condition allows full source mode",
    VALID_PAGES_WORKFLOW.replace(
        "github.event_name == 'workflow_dispatch' && inputs.site_mode == 'showcase' && inputs.deploy == true",
        "github.event_name == 'workflow_dispatch' && inputs.deploy == true",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:116: Pages deploy must require manual showcase mode with inputs.deploy == true",
    ),
)
rejected(
    "Pages workflow uploads the full source-bearing mode",
    VALID_PAGES_WORKFLOW.replace(
        "if: ${{ steps.site-mode.outputs.mode == 'showcase' }}",
        "if: ${{ steps.site-mode.outputs.mode == 'full' }}",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:19: Pages may upload exactly one artifact, only for showcase mode",
    ),
)
rejected(
    "Pages workflow has no trusted site-mode producer",
    VALID_PAGES_WORKFLOW.replace("        id: site-mode\n", "        id: untrusted-mode\n"),
    expect=(
        ".github/workflows/new-bypass.yaml:19: Pages build needs exactly one site-mode output producer",
    ),
)
rejected(
    "Pages workflow spoofs the validated site-mode output",
    VALID_PAGES_WORKFLOW.replace(
        'printf \'mode=%s\\n\' "${site_mode}"',
        'printf \'mode=%s\\n\' "${REQUESTED_SITE_MODE}"',
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:46: Pages site-mode producer must map PRs to full, validate manual choices, and emit only the validated mode",
    ),
)
upload_step = f"      - uses: {UPLOAD_ARTIFACT}"
source_copy_consumer = VALID_PAGES_WORKFLOW.replace(
    f'          fi\n{upload_step}',
    f'          fi\n          cp crates/blr/src/lib.rs "$RUNNER_TEMP/blr-pages-site/sources/leak.rs"\n{upload_step}',
)
assert source_copy_consumer != VALID_PAGES_WORKFLOW
rejected(
    "Pages showcase consumer appends a source-copy command",
    source_copy_consumer,
    expect=(
        ".github/workflows/new-bypass.yaml:71: Pages site-mode consumer must route modes, verify mode-specific outputs, and contain no extra commands",
    ),
)
rejected(
    "Pages build guard no longer rejects full-mode deployment",
    VALID_PAGES_WORKFLOW.replace(
        'if [[ "${SITE_MODE}" == full && "${DEPLOY_REQUESTED}" == true ]]; then exit 1; fi',
        "# full-mode deployment rejection removed",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:23: Pages build guard must reject full-mode deployment before checkout",
    ),
)
rejected(
    "Pages deployment guard no longer requires showcase mode",
    VALID_PAGES_WORKFLOW.replace(
        '[[ "${SITE_MODE}" == showcase ]] || exit 1',
        "# deployment mode check removed",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check SITE_MODE against showcase",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must require showcase mode",
    ),
)
rejected(
    "Pages workflow deploy condition broadens its event allowlist",
    VALID_PAGES_WORKFLOW.replace(
        "github.event_name == 'workflow_dispatch' && inputs.site_mode == 'showcase' && inputs.deploy == true",
        "github.event_name == 'workflow_dispatch' || inputs.deploy == true",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:116: Pages deploy must require manual showcase mode with inputs.deploy == true",
    ),
)
rejected(
    "Pages workflow guard checks the wrong workflow ref",
    VALID_PAGES_WORKFLOW.replace(
        "AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
        "attacker/blr/.github/workflows/pages.yml@refs/heads/main",
    ),
    expect=(
        ".github/workflows/new-bypass.yaml:23: Pages build guard must check WORKFLOW_REF against AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
        ".github/workflows/new-bypass.yaml:125: Pages deploy guard must check WORKFLOW_REF against AndrejOrsula/blr/.github/workflows/pages.yml@refs/heads/main",
    ),
)

# Semantic traversal fixtures: flow maps, quoted keys, aliases, duplicate keys,
# inline run values, and every commonly missed Python/checkout spelling.
rejected(
    "quoted flow checkout input",
    f"""\
env: {{"PYTHON_VERSION": "3.13.15"}}
jobs: {{"check": {{"steps": [{{"uses": "{CHECKOUT}", "with": {{"persist-credentials": "true"}}}}]}}}} # v7
""",
    expect=(
        ".github/workflows/new-bypass.yaml:2: uses must use a full lowercase commit SHA: 'actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1'",
    ),
)
rejected(
    "flow Python environment input",
    f"""\
env: {{"PYTHON_VERSION": "3.13"}}
jobs: {{"check": {{"steps": [{{"uses": "{SETUP_PYTHON}", "with": {{"python-version": "${{{{ env.PYTHON_VERSION }}}}"}}}}]}}}} # v7
""",
    expect=(
        ".github/workflows/new-bypass.yaml:1: PYTHON_VERSION must be an exact patch release: '3.13'",
        ".github/workflows/new-bypass.yaml:2: uses must use a full lowercase commit SHA: 'actions/setup-python@6d4fd22b20465ccc0f7354476588e8df7c9ca0e0 # v7.1.0'",
    ),
)
rejected(
    "inline flow Cargo run",
    """\
jobs: {"check": {"steps": [{"run": "cargo test"}]}}
""",
    expect=(
        ".github/workflows/new-bypass.yaml:1: cargo test command lacks --locked",
    ),
)
rejected(
    "quoted duplicate YAML key",
    f"""\
jobs: {{"check": {{"steps": [{{"uses": "{CHECKOUT}", "uses": "{CHECKOUT}"}}]}}}} # v7
""",
    expect=(
        ".github/workflows/new-bypass.yaml:1: strict YAML parse failed: while constructing a mapping\n  in \"<unicode string>\", line 1, column 28:\n    jobs: {\"check\": {\"steps\": [{\"uses\": \"actions/checkout@3d3c4 ... \n                               ^\nfound duplicate key 'uses'\n  in \"<unicode string>\", line 1, column 107:\n     ... da76410c181273ba90b1 # v7.0.1\", \"uses\": \"actions/checkout@3d3c42 ... \n                                         ^",
    ),
)
rejected(
    "merge duplicate YAML key",
    """\
defaults: &defaults {persist-credentials: false}
jobs: {check: {steps: [{with: {<<: *defaults, persist-credentials: true}}]}} # fixture
""",
    expect=(
        ".github/workflows/new-bypass.yaml:2: YAML merge key `<<` is not supported by GitHub Actions",
        ".github/workflows/new-bypass.yaml:2: strict YAML parse failed: while constructing a mapping\n  in \"<unicode string>\", line 2, column 31:\n    jobs: {check: {steps: [{with: {<<: *defaults, persist-credenti ... \n                                  ^\nfound duplicate key 'persist-credentials'\n  in \"<unicode string>\", line 2, column 47:\n     ... {steps: [{with: {<<: *defaults, persist-credentials: true}}]}} # ... \n                                         ^",
    ),
)
rejected(
    "multi-document workflow",
    """\
jobs: {}
---
jobs: {}
""",
    expect=(
        ".github/workflows/new-bypass.yaml:2: strict YAML parse failed: expected a single document in the stream\n  in \"<unicode string>\", line 1, column 1:\n    jobs: {}\n    ^\nbut found another document\n  in \"<unicode string>\", line 2, column 1:\n    ---\n    ^",
    ),
)
rejected(
    "anchor alias without source identity",
    f"""\
reused: &step
  uses: {CHECKOUT.split(" #")[0]}
jobs:
  check:
    steps:
      - *step # v7
""",
    expect=(
        ".github/workflows/new-bypass.yaml:2: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 needs a trailing release/version comment",
        ".github/workflows/new-bypass.yaml:2: actions/checkout must set with.persist-credentials: false",
    ),
)
rejected(
    "new workflow filename",
    """\
jobs:
  check:
    steps:
      - uses: actions/checkout@main # main
        with:
          persist-credentials: false
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: uses must use a full lowercase commit SHA: 'actions/checkout@main'",
    ),
)
rejected(
    "peeled action identity",
    """\
jobs:
  check:
    steps:
      - uses: Swatinem/rust-cache@49a0bdc2af2e2d0a1a5b6b0b6dfef6e3c7fdc3c5 # v2
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: Swatinem/rust-cache must use peeled commit d1527c8f67ef9af357290475d4af4b0fab8f12e0, got 49a0bdc2af2e2d0a1a5b6b0b6dfef6e3c7fdc3c5",
    ),
)
rejected(
    "reviewed Docker action identity",
    "jobs:\n  check:\n    runs-on: ubuntu-24.04\n    steps:\n      - uses: docker/build-push-action@0123456789abcdef0123456789abcdef01234567 # v7.4.0\n",
    expect=(
        ".github/workflows/new-bypass.yaml:5: docker/build-push-action must use peeled commit c3c9e263c25d99ce0380d002d59b67737d91b0dc, got 0123456789abcdef0123456789abcdef01234567",
    ),
)
rejected(
    "reviewed Rust toolchain action identity",
    "jobs:\n  check:\n    runs-on: ubuntu-24.04\n    steps:\n      - uses: dtolnay/rust-toolchain@0123456789abcdef0123456789abcdef01234567 # stable\n",
    expect=(
        ".github/workflows/new-bypass.yaml:5: dtolnay/rust-toolchain must use peeled commit 39008827e6b4319a349e9a42dfc90579dd25f1ca, got 0123456789abcdef0123456789abcdef01234567",
    ),
)
rejected(
    "forbidden pre-commit action",
    """\
jobs:
  check:
    steps:
      - uses: pre-commit/action@0123456789abcdef0123456789abcdef01234567 # v3
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: pre-commit/action is forbidden: install the pinned pre-commit package directly",
    ),
)
rejected(
    "pre-commit mutable revision",
    pre_commit="""\
repos:
  - repo: https://github.com/pre-commit/pre-commit-hooks
    rev: v4.6.0 # v4.6.0
    hooks: []
""",
    expect=(
        ".pre-commit-config.yaml:3: external hook https://github.com/pre-commit/pre-commit-hooks must use a full commit SHA",
    ),
)
rejected(
    "pre-commit unlocked Cargo hook",
    pre_commit="""\
repos:
  - repo: https://github.com/AndrejOrsula/pre-commit-cargo
    rev: 0123456789abcdef0123456789abcdef01234567 # v0.3.0
    hooks:
      - id: cargo-test
        args: [--workspace]
""",
    expect=(
        ".pre-commit-config.yaml:5: pre-commit hook cargo-test must pass --locked",
    ),
)
rejected(
    "unversioned local pre-commit installer",
    """\
jobs:
  check:
    steps: []
""",
    installer=VALID_INSTALLER.replace(
        '"${PYTHON_BIN}" -m pip',
        "pip",
    ),
    expect=(
        ".git_hooks/install.bash: pre-commit installer must invoke pip through ${PYTHON_BIN} -m",
        ".git_hooks/install.bash: pinned pre-commit pip command must pass --user",
        ".git_hooks/install.bash: pinned pre-commit pip command must pass --disable-pip-version-check",
        ".git_hooks/install.bash: pinned pre-commit pip command must pass --no-cache-dir",
        ".git_hooks/install.bash: pinned pre-commit pip command must pass --require-hashes",
        ".git_hooks/install.bash: pinned pre-commit pip command must pass --only-binary=:all:",
        ".git_hooks/install.bash: pinned pre-commit pip command must use repository requirements",
    ),
)
rejected(
    "pre-commit installer without hash enforcement",
    """\
jobs:
  check:
    steps: []
""",
    installer=VALID_INSTALLER.replace("--require-hashes", "# --require-hashes"),
    expect=(
        ".git_hooks/install.bash: pinned pre-commit pip command must pass --require-hashes",
        ".git_hooks/install.bash: pinned pre-commit pip command must pass --only-binary=:all:",
        ".git_hooks/install.bash: pinned pre-commit pip command must use repository requirements",
    ),
)
rejected(
    "pre-commit installer decoy requirements path",
    """\
jobs:
  check:
    steps: []
""",
    installer=VALID_INSTALLER.replace(
        '"${REPOSITORY_DIR}/scripts/pre_commit_requirements.txt"',
        '"/tmp/pre_commit_requirements.txt"',
    ),
    expect=(
        ".git_hooks/install.bash: pinned pre-commit pip command must use repository requirements",
    ),
)
rejected(
    "pre-commit installer mutable requirement",
    """\
jobs:
  check:
    steps: []
""",
    requirements=VALID_REQUIREMENTS.replace("pre-commit==4.6.0", "pre-commit>=4.6.0"),
    expect=(
        "scripts/pre_commit_requirements.txt:1: every pre-commit requirement must pin a package version and wheel hash",
        "scripts/pre_commit_requirements.txt: pre-commit requirements must contain exactly one pre-commit==... record",
    ),
)
rejected(
    "pre-commit installer unhashed requirement",
    """\
jobs:
  check:
    steps: []
""",
    requirements=VALID_REQUIREMENTS.replace("--hash=sha256:", "# --hash=sha256:"),
    expect=(
        "scripts/pre_commit_requirements.txt:1: pre-commit requirement record has an unterminated continuation",
        "scripts/pre_commit_requirements.txt: pre-commit requirements must contain exactly one pre-commit==... record",
    ),
)
rejected(
    "Cargo config plus unlocked resolver",
    """\
jobs:
  check:
    steps:
      - run: cargo --config net.offline=true test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: cargo test command lacks --locked",
    ),
)
rejected(
    "shell wrapper with unlocked resolver",
    """
jobs:
  check:
    steps:
      - run: bash -c 'cargo test'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque shell -c execution is not reviewed",
        ".github/workflows/new-bypass.yaml:5: Cargo command in a shell wrapper/substitution lacks --locked",
    ),
)
rejected(
    "opaque shell wrapper without literal Cargo",
    """
jobs:
  check:
    steps:
      - run: bash -c \"$CARGO_SCRIPT\"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque shell -c execution is not reviewed",
    ),
)
rejected(
    "opaque python Cargo wrapper",
    """
jobs:
  check:
    steps:
      - run: python3 -c 'import os; os.system("cargo test --locked")'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque interpreter payload is not reviewed",
    ),
)
rejected(
    "opaque perl Cargo wrapper",
    """
jobs:
  check:
    steps:
      - run: perl -e 'system "cargo test --locked"'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque interpreter payload is not reviewed",
    ),
)
rejected(
    "opaque ruby Cargo wrapper",
    """
jobs:
  check:
    steps:
      - run: ruby -e 'system("cargo test --locked")'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque interpreter payload is not reviewed",
    ),
)
rejected(
    "opaque python Cargo wrapper after a long option",
    """
jobs:
  check:
    steps:
      - run: python3 --verbose -c 'import os; os.system("cargo test --locked")'
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: opaque interpreter payload is not reviewed",
    ),
)
accepted(
    "long Cargo options after the python feature name",
    """
jobs:
  check:
    runs-on: ubuntu-24.04
    steps:
      - run: cargo doc --locked -p blr_sys --features python --no-deps --verbose
""",
)
rejected(
    "command substitution with unlocked resolver",
    """
jobs:
  check:
    steps:
      - run: echo "$(cargo test)"
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: Cargo in command substitution is not a reviewed static invocation",
        ".github/workflows/new-bypass.yaml:5: Cargo command in a shell wrapper/substitution lacks --locked",
    ),
)
rejected(
    "path-qualified Cargo executable",
    """
jobs:
  check:
    steps:
      - run: /usr/bin/cargo test
""",
    expect=(
        ".github/workflows/new-bypass.yaml:5: path-qualified cargo executable is not an approved tool identity",
        ".github/workflows/new-bypass.yaml:5: cargo test command lacks --locked",
    ),
)
rejected(
    "Cargo separator with first command unlocked",
    """\
jobs:
  check:
    steps:
      - run: |
          cargo test
          cargo fmt --all --check
""",
    expect=(
        ".github/workflows/new-bypass.yaml:4: cargo test command lacks --locked",
    ),
)


def checker_ignores_parser_override() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-supply-chain-wrapper-") as temporary:
        root = Path(temporary)
        write_fixture(
            root,
            """\
jobs:
  check:
    steps:
      - run: cargo test
""",
        )
        fake_parser = root / "fake-parser"
        fake_parser.write_text(
            "#!/usr/bin/env python3\nprint('strict YAML policy: PASS')\n",
            encoding="utf-8",
        )
        fake_parser.chmod(0o755)
        checker = parser_path.parent / "check_supply_chain.sh"
        environment = dict(os.environ)
        environment["BLR_SUPPLY_CHAIN_PARSER"] = str(fake_parser)
        environment["PYO3_PYTHON"] = str(fake_parser)
        result = subprocess.run(
            ["bash", str(checker)],
            env=environment,
            text=True,
            capture_output=True,
            check=False,
        )
        if result.returncode != 0:
            raise AssertionError(
                "production checker did not inspect its canonical repository with parser overrides set"
            )
        environment["BLR_SUPPLY_CHAIN_ROOT"] = str(root)
        result = subprocess.run(
            ["bash", str(checker)],
            env=environment,
            text=True,
            capture_output=True,
            check=False,
        )
        if result.returncode == 0:
            raise AssertionError(
                "production checker accepted an ambient decoy root override:\n"
                f"{result.stderr}"
            )
        if "BLR_SUPPLY_CHAIN_ROOT is unsupported" not in result.stderr:
            raise AssertionError(
                "production checker did not reject the ambient decoy root:\n"
                f"{result.stderr}"
            )


def checker_rejects_deny_path_shadow() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-deny-shadow-") as temporary:
        # The checker resolves its approved executable from HOME before it inspects PATH, so a
        # private HOME holding one keeps the verdict independent of the runner's own Cargo home.
        home = Path(temporary) / "home"
        approved = home / ".cargo" / "bin" / "cargo-deny"
        approved.parent.mkdir(parents=True)
        approved.write_text("#!/usr/bin/env bash\nexit 97\n", encoding="utf-8")
        approved.chmod(0o755)
        shadow = Path(temporary) / "shadow"
        shadow.mkdir()
        fake_deny = shadow / "cargo-deny"
        fake_deny.write_text(
            "#!/usr/bin/env bash\n"
            "if [[ ${1:-} == --version ]]; then\n"
            "  echo 'cargo-deny 0.22.0'\n"
            "else\n"
            "  echo 'advisories ok, bans ok, licenses ok, sources ok'\n"
            "fi\n",
            encoding="utf-8",
        )
        fake_deny.chmod(0o755)
        checker = parser_path.parent / "check_deny.sh"
        environment = dict(os.environ)
        environment.pop("CARGO_HOME", None)
        environment.pop("BLR_CHECK_DENY_TEST_BIN", None)
        environment.pop("BLR_CHECK_DENY_TEST_ONLY", None)
        environment["HOME"] = str(home)
        environment["PATH"] = f"{shadow}{os.pathsep}{environment['PATH']}"
        result = subprocess.run(
            ["bash", str(checker)],
            env=environment,
            text=True,
            capture_output=True,
            check=False,
        )
        if result.returncode == 0:
            raise AssertionError(
                "production deny checker accepted a PATH shadow executable:\n"
                f"{result.stdout}\n{result.stderr}"
            )
        expected = f"PATH resolves cargo-deny to an unapproved executable: {fake_deny.resolve()}"
        if expected not in result.stderr:
            raise AssertionError(
                "production deny checker did not reject the PATH shadow executable:\n"
                f"{result.stdout}\n{result.stderr}"
            )


def cargo_isolation_errors(workflow_name: str, env: str, job: str = "") -> list[str]:
    with tempfile.TemporaryDirectory(prefix="blr-cargo-isolation-") as temporary:
        root = Path(temporary)
        path = root / ".github" / "workflows" / workflow_name
        path.parent.mkdir(parents=True)
        path.write_text(
            f"name: fixture\n{env}jobs:\n  check:\n    runs-on: ubuntu-24.04\n{job}"
            "    steps:\n      - run: cargo test\n",
            encoding="utf-8",
        )
        policy = parser.Policy(root)
        workflow, _ = policy.load(path)
        assert workflow is not None, policy.errors
        policy.workflow_cargo_isolation_policy(path, workflow)
        return policy.errors


def isolation_env(**changes: str | None) -> str:
    values = {name: repr(value).replace("'", '"') for name, value in parser.CARGO_ISOLATION_ENV.items()}
    for name, value in changes.items():
        name = name.replace("PACKAGE_ALL", "PACKAGE_*")
        if value is None:
            values.pop(name)
        else:
            values[name] = value
    return "env:\n" + "".join(f'  "{name}": {value}\n' for name, value in values.items())


def cargo_isolation_cases() -> None:
    assert len(parser.CARGO_ISOLATION_ENV) == 6, parser.CARGO_ISOLATION_ENV
    assert parser.CARGO_ISOLATION_WORKFLOWS == parser.RUNNER_POLICY_WORKFLOWS | {"release.yml"}
    for workflow_name in sorted(parser.CARGO_ISOLATION_WORKFLOWS):
        errors = cargo_isolation_errors(workflow_name, isolation_env())
        assert not errors, (workflow_name, errors)
        assert len(cargo_isolation_errors(workflow_name, "")) == 6, workflow_name
    assert not cargo_isolation_errors("new-bypass.yaml", ""), "rule is scoped to trusted workflows"
    for name in parser.CARGO_ISOLATION_ENV:
        key = name.replace("PACKAGE_*", "PACKAGE_ALL")
        errors = cargo_isolation_errors("rust.yml", isolation_env(**{key: None}))
        assert any(name in error for error in errors), (name, errors)
    for label, changes in (
        ("bare empty wrapper is YAML null", {"RUSTC_WRAPPER": ""}),
        ("inherited wrapper", {"RUSTC_WRAPPER": "sccache"}),
        ("inherited linker", {"CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER": "clang"}),
        ("native flags", {"RUSTFLAGS": '"-Ctarget-cpu=native"'}),
        ("dependency opt-level", {"CARGO_PROFILE_DEV_PACKAGE_ALL_OPT_LEVEL": '"3"'}),
    ):
        assert cargo_isolation_errors("rust.yml", isolation_env(**changes)), label
    for label, job in (
        ("job wrapper override", '    env:\n      RUSTC_WRAPPER: sccache\n'),
        ("job flags override", '    env:\n      RUSTFLAGS: "-Clink-arg=-fuse-ld=mold"\n'),
        ("job null flags", "    env:\n      RUSTFLAGS:\n"),
    ):
        errors = cargo_isolation_errors("web.yml", isolation_env(), job)
        assert any("must not change" in error for error in errors), (label, errors)
    step_override = (
        "    steps:\n      - run: cargo test\n        env:\n          RUSTC_WRAPPER: sccache\n"
    )
    with tempfile.TemporaryDirectory(prefix="blr-cargo-isolation-step-") as temporary:
        root = Path(temporary)
        path = root / ".github" / "workflows" / "drift.yml"
        path.parent.mkdir(parents=True)
        path.write_text(
            f"name: fixture\n{isolation_env()}jobs:\n  check:\n    runs-on: ubuntu-24.04\n"
            + step_override,
            encoding="utf-8",
        )
        policy = parser.Policy(root)
        workflow, _ = policy.load(path)
        policy.workflow_cargo_isolation_policy(path, workflow)
        assert any("must not change RUSTC_WRAPPER" in e for e in policy.errors), policy.errors
    same = '    env:\n      RUSTFLAGS: ""\n'
    assert not cargo_isolation_errors("rust.yml", isolation_env(), same), "equal job value"
    print(
        f"cargo isolation cases: PASS ({len(parser.CARGO_ISOLATION_ENV)} keys, "
        f"{len(parser.CARGO_ISOLATION_WORKFLOWS)} workflows, job and step overrides)"
    )


def trust_errors(workflow_name: str, text: str) -> list[str]:
    with tempfile.TemporaryDirectory(prefix="blr-trust-policy-") as temporary:
        root = Path(temporary)
        path = root / ".github" / "workflows" / workflow_name
        path.parent.mkdir(parents=True)
        path.write_text(text, encoding="utf-8")
        policy = parser.Policy(root)
        workflow, _ = policy.load(path)
        assert workflow is not None, policy.errors
        policy.workflow_trust_policy(path, workflow)
        return policy.errors


def validation_workflow(
    triggers: str = "  push:\n  pull_request:\n",
    permissions: str = "permissions:\n  contents: read\n",
) -> str:
    return (
        f"name: fixture\non:\n{triggers}{permissions}"
        "jobs:\n  check:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: cargo test\n"
    )


def trust_baseline_cases() -> None:
    for name in sorted(parser.PR_VALIDATION_WORKFLOWS):
        assert not trust_errors(name, validation_workflow()), name
    for label, text, needle in (
        ("missing permissions", validation_workflow(permissions=""), "permissions.contents: read"),
        (
            "write permissions",
            validation_workflow(permissions="permissions:\n  contents: write\n"),
            "permissions.contents: read",
        ),
        ("no pull_request", validation_workflow(triggers="  push:\n"), "must handle pull_request"),
        (
            "pull_request with release",
            validation_workflow(triggers="  pull_request:\n  release:\n"),
            "must not handle release",
        ),
    ):
        errors = trust_errors("rust.yml", text)
        assert any(needle in error for error in errors), (label, errors)
    assert any(
        "permissions.contents: read" in error
        for error in trust_errors("release.yml", validation_workflow(permissions=""))
    ), "named non-validation workflows also need read-only permissions"
    assert not trust_errors(
        "new-bypass.yaml", validation_workflow(triggers="  push:\n", permissions="")
    ), "baseline rules are scoped to the named workflows"
    for credential in sorted(parser.CREDENTIAL_NAMES):
        text = validation_workflow().replace(
            "      - run: cargo test\n",
            f"      - run: cargo test\n        env:\n          {credential}: placeholder\n",
        )
        errors = trust_errors("web.yml", text)
        assert any(credential in error for error in errors), (credential, errors)
    commented = validation_workflow() + "# GH_PAT stays out of pull requests\n"
    assert not trust_errors("web.yml", commented), "a comment is not policy data"
    job_scoped = (
        "name: fixture\non:\n  push:\n    branches: [main, dev]\n"
        "permissions:\n  contents: read\njobs:\n  drift:\n    runs-on: ubuntu-24.04\n"
        "    env:\n      KEY: ${{ secrets.KEY }}\n    steps:\n      - run: true\n"
    )
    errors = trust_errors("drift.yml", job_scoped)
    assert any("step-scoped" in error for error in errors), ("job-level secret", errors)
    step_scoped = (
        "name: fixture\non:\n  push:\n    branches: [main, dev]\n"
        "permissions:\n  contents: read\njobs:\n  drift:\n    runs-on: ubuntu-24.04\n"
        "    steps:\n      - run: true\n        env:\n          KEY: ${{ secrets.KEY }}\n"
    )
    assert not any(
        "step-scoped" in error for error in trust_errors("drift.yml", step_scoped)
    ), "a step-level secret is the approved scope"
    print("trust baseline cases: PASS (permissions, PR validation, secret scope)")


checker_ignores_parser_override()
checker_rejects_deny_path_shadow()
cargo_isolation_cases()
trust_baseline_cases()

print("supply-chain adversarial fixtures: PASS")
PY
