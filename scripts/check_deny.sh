#!/usr/bin/env bash
# Advisory gate oracle: run the repository-pinned cargo-deny with a verdict
# that cannot render a parser/database failure as green.
#
# The pinned version is single-sourced from `CARGO_DENY_VERSION` in
# `.github/workflows/rust.yml` (the CI `deny` job installs exactly that version via
# taiki-e/install-action; run the same version locally, e.g.
# `cargo install cargo-deny --locked --version <pin>`). The executable is resolved
# directly from `${CARGO_HOME}/bin/cargo-deny`, not through ambient PATH lookup;
# this keeps a same-version-looking decoy `cargo-deny` from turning the oracle
# green. Rationale: during the
# 2026-08-02 audit an old local cargo-deny (0.18.2) rejected a CVSS-4 advisory
# BEFORE evaluation — advisories must never be reported green off a parser failure,
# and local/CI runs must agree on the tool version.
#
# The oracle (shared by both modes): a run is a clean pass ONLY when
#   (1) the exit code is 0,
#   (2) every requested check printed its `<check> ok` verdict, and
#   (3) no parser/database failure text appears — including the WARN-class record
#       skips ("unknown toml table", "unable to parse …") that cargo-deny 0.20.x
#       emits while still exiting 0: a record the pinned parser cannot read must
#       fail the gate, never be silently dropped.
#
# Modes:
#   scripts/check_deny.sh
#       Positive gate: assert the pin, run
#       `cargo deny check advisories bans licenses sources`, require a clean pass.
#   scripts/check_deny.sh --manifest-path web/bridge/Cargo.toml
#       Run the same strict gate against a standalone manifest, with the repository
#       deny.toml selected explicitly. Relative manifest paths are rooted at the
#       repository root and resolved paths must remain inside the checkout.
#   scripts/check_deny.sh --cargo-home "${CARGO_HOME:?}" [other options]
#       Resolve the pinned executable from an explicit Cargo home instead of the
#       user's default `~/.cargo`. The argument is the reviewed seam for CI jobs that
#       isolate Cargo and rustup state below the runner's temporary directory (a
#       jobs). An ambient CARGO_HOME, when also set, must resolve to the same
#       directory; the selected home is exported to cargo-deny's child processes.
#   scripts/check_deny.sh --expect-parse-failure
#       Negative self-test, three demonstrations (temp dirs only; the real deny.toml and
#       the real advisory-db cache are never written):
#         0. colorized verdicts: a fully green run whose verdicts carry ANSI escapes must
#            still read as a clean pass (CI sets CARGO_TERM_COLOR=always);
#         1. broken database SOURCE: an unfetchable db-url — cargo-deny itself exits
#            nonzero and the oracle is red;
#         2. broken database RECORD: a corrupted advisory in a COPY of the local
#            advisory-db cache — cargo-deny 0.20.2 exits 0 with a WARN, and the
#            oracle must STILL be red (the 0.18.2 blindspot, closed).
#       Requires a populated local advisory-db cache (run the positive mode first).
#
# When GITHUB_STEP_SUMMARY is set, a distinct `advisory: PASS/FAIL` row is appended.
# Tests may set BLR_CHECK_DENY_TEST_BIN together with BLR_CHECK_DENY_TEST_ONLY=1
# outside CI to inject a deterministic fake executable. The seam is rejected in
# CI and is never consulted by ordinary invocations.
set -euo pipefail

SCRIPT_PATH="$(readlink -f -- "${BASH_SOURCE[0]}")"
REPO_ROOT="$(cd -- "$(dirname -- "${SCRIPT_PATH}")/.." && pwd -P)"
cd "${REPO_ROOT}"

summary() {
  if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
    echo "$1" >>"${GITHUB_STEP_SUMMARY}"
  fi
}

# Parser/database failure markers. `error…` covers hard failures even when the exit
# code lies; the parse/fetch/load phrases cover database-level failures; the last two
# cover 0.20.x's WARN-class record skips that keep exit code 0.
PARSE_FAILURE_MARKERS='error\[|error:|failed to parse|unable to parse|failed to fetch|failed to load|unknown toml table|invalid advisory'

# oracle <rc> <output_file> <check>...
# Returns 0 for a clean pass; otherwise prints the reason and returns 1.
#
# The output is stripped of ANSI escapes first. cargo-deny colorizes each verdict when it thinks
# it is writing to a terminal or when `CARGO_TERM_COLOR=always` is set — which the CI workflow
# does set repository-wide — and `advisories \e[32mok\e[0m` does not contain the literal
# `advisories ok`. Every invocation below also passes `--color never`; the stripping is the
# belt-and-braces half, because reading a green gate as red is the failure mode that hurts least
# but reading a red gate as green would be silent.
oracle() {
  local rc="$1" out="$2"
  shift 2
  if [[ ${rc} -ne 0 ]]; then
    echo "cargo deny exited ${rc}"
    return 1
  fi
  local plain
  plain="$(sed -E 's/\x1b\[[0-9;]*[A-Za-z]//g' "${out}")"
  # A clean pass must carry every requested per-check verdict; a check that died
  # before evaluation (e.g. an advisory-database parse failure) cannot print its `ok`.
  local check
  for check in "$@"; do
    if ! grep -q "${check} ok" <<<"${plain}"; then
      echo "missing '${check} ok' verdict despite exit 0"
      return 1
    fi
  done
  if grep -Eiq "${PARSE_FAILURE_MARKERS}" <<<"${plain}"; then
    echo "parser/database failure text present despite exit 0"
    return 1
  fi
  return 0
}

MODE="positive"
MANIFEST_INPUT=""
MANIFEST_SEEN=0
MODE_SEEN=0
CARGO_HOME_INPUT=""
CARGO_HOME_SEEN=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --expect-parse-failure)
      if [[ ${MODE_SEEN} -ne 0 ]]; then
        echo "ERROR: duplicate --expect-parse-failure" >&2
        exit 2
      fi
      MODE="negative"
      MODE_SEEN=1
      shift
      ;;
    --manifest-path)
      if [[ ${MANIFEST_SEEN} -ne 0 ]]; then
        echo "ERROR: duplicate --manifest-path" >&2
        exit 2
      fi
      if [[ $# -lt 2 || -z "$2" || "$2" == --* ]]; then
        echo "ERROR: --manifest-path requires a Cargo.toml path" >&2
        exit 2
      fi
      MANIFEST_INPUT="$2"
      MANIFEST_SEEN=1
      shift 2
      ;;
    --cargo-home)
      if [[ ${CARGO_HOME_SEEN} -ne 0 ]]; then
        echo "ERROR: duplicate --cargo-home" >&2
        exit 2
      fi
      if [[ $# -lt 2 || -z "$2" || "$2" == --* ]]; then
        echo "ERROR: --cargo-home requires a directory" >&2
        exit 2
      fi
      CARGO_HOME_INPUT="$2"
      CARGO_HOME_SEEN=1
      shift 2
      ;;
    *)
      echo "ERROR: unknown argument: $1 (usage: $0 [--manifest-path Cargo.toml] [--cargo-home DIR] [--expect-parse-failure])" >&2
      exit 2
      ;;
  esac
done

if [[ ${CARGO_HOME_SEEN} -eq 1 ]]; then
  if [[ ${BLR_CHECK_DENY_TEST_BIN+x} ]]; then
    echo "ERROR: --cargo-home cannot be combined with BLR_CHECK_DENY_TEST_BIN" >&2
    exit 2
  fi
  if ! SELECTED_CARGO_HOME="$(cd -- "${CARGO_HOME_INPUT}" 2>/dev/null && pwd -P)"; then
    echo "ERROR: --cargo-home is not a directory: ${CARGO_HOME_INPUT}" >&2
    exit 2
  fi
fi

MANIFEST_PATH=""
if [[ ${MANIFEST_SEEN} -eq 1 ]]; then
  if [[ "$(basename -- "${MANIFEST_INPUT}")" != Cargo.toml ]]; then
    echo "ERROR: --manifest-path must name Cargo.toml" >&2
    exit 2
  fi
  if ! MANIFEST_PATH="$(realpath -e -- "${MANIFEST_INPUT}" 2>/dev/null)"; then
    echo "ERROR: --manifest-path does not exist: ${MANIFEST_INPUT}" >&2
    exit 2
  fi
  if [[ ! -f "${MANIFEST_PATH}" || "${MANIFEST_PATH}" != "${REPO_ROOT}"/* ]]; then
    echo "ERROR: --manifest-path must resolve to a file inside ${REPO_ROOT}" >&2
    exit 2
  fi
fi

# --- Pin assertion -----------------------------------------------------------------
PIN="$(sed -n 's/^[[:space:]]*CARGO_DENY_VERSION:[[:space:]]*"\([0-9][0-9.]*\)".*$/\1/p' \
  "${REPO_ROOT}/.github/workflows/rust.yml" | head -n 1)"
if [[ -z "${PIN}" ]]; then
  echo "ERROR: CARGO_DENY_VERSION pin not found in .github/workflows/rust.yml" >&2
  summary "advisory: **FAIL** — cargo-deny pin missing from rust.yml"
  exit 1
fi

# Resolve the tool by its exact installation location. A caller may use an
# explicit, non-CI test seam, but a normal run cannot choose a binary by PATH or
# by an unreviewed environment variable. CARGO_HOME is pinned to the user's
# default Cargo installation root, or to the explicit `--cargo-home` argument, for
# the same reason: otherwise it is a second ambient executable override.
if [[ ${CARGO_HOME_SEEN} -eq 1 ]]; then
  CARGO_HOME_DIR="${SELECTED_CARGO_HOME}"
  if [[ ${CARGO_HOME+x} ]]; then
    if ! AMBIENT_CARGO_HOME="$(cd -- "${CARGO_HOME}" 2>/dev/null && pwd -P)" \
      || [[ "${AMBIENT_CARGO_HOME}" != "${CARGO_HOME_DIR}" ]]; then
      echo "ERROR: CARGO_HOME (${CARGO_HOME}) disagrees with --cargo-home (${CARGO_HOME_DIR})" >&2
      summary "advisory: **FAIL** — ambient CARGO_HOME disagrees with --cargo-home"
      exit 1
    fi
  fi
  export CARGO_HOME="${CARGO_HOME_DIR}"
else
  CARGO_HOME_DIR="${CARGO_HOME:-${HOME}/.cargo}"
fi
if ! CARGO_HOME_DIR="$(cd -- "${CARGO_HOME_DIR}" 2>/dev/null && pwd -P)"; then
  echo "ERROR: cargo home is unavailable: ${CARGO_HOME:-${HOME}/.cargo}" >&2
  summary "advisory: **FAIL** — cargo home is unavailable"
  exit 1
fi
# What must be rejected is a CARGO_HOME that *redirects* the lookup -- the second
# ambient executable override the note above is about. Rejecting the variable's
# mere presence rejected more than that: `dtolnay/rust-toolchain` exports
# CARGO_HOME="$HOME/.cargo" into GITHUB_ENV for every job it runs in, which is
# the value this script resolves to anyway, so this gate failed on every CI run
# before cargo-deny was consulted at all. Compare the resolved paths instead, so
# a redirect is still refused and a redundant restatement of the default is not.
if [[ ${CARGO_HOME_SEEN} -eq 0 && ${CARGO_HOME+x} && -z ${BLR_CHECK_DENY_TEST_BIN+x} ]]; then
  DEFAULT_CARGO_HOME_DIR="${HOME}/.cargo"
  if DEFAULT_RESOLVED="$(cd -- "${DEFAULT_CARGO_HOME_DIR}" 2>/dev/null && pwd -P)"; then
    DEFAULT_CARGO_HOME_DIR="${DEFAULT_RESOLVED}"
  fi
  if [[ "${CARGO_HOME_DIR}" != "${DEFAULT_CARGO_HOME_DIR}" ]]; then
    echo "ERROR: CARGO_HOME override is unsupported; install cargo-deny in the default Cargo home" >&2
    summary "advisory: **FAIL** — ambient CARGO_HOME executable override rejected"
    exit 1
  fi
fi
if [[ ${BLR_CHECK_DENY_TEST_BIN+x} ]]; then
  if [[ ${BLR_CHECK_DENY_TEST_ONLY:-} != 1 || ${CI+x} ]]; then
    echo "ERROR: BLR_CHECK_DENY_TEST_BIN requires BLR_CHECK_DENY_TEST_ONLY=1 outside CI" >&2
    summary "advisory: **FAIL** — test-only cargo-deny injection rejected"
    exit 1
  fi
  DENY_BIN="$(readlink -f -- "${BLR_CHECK_DENY_TEST_BIN}")"
else
  DENY_BIN="${CARGO_HOME_DIR}/bin/cargo-deny"
  if [[ ! -f "${DENY_BIN}" || ! -x "${DENY_BIN}" ]]; then
    echo "ERROR: exact cargo-deny executable is missing or not executable: ${DENY_BIN}" >&2
    echo "  Install the pinned version: cargo install cargo-deny --locked --version ${PIN}" >&2
    summary "advisory: **FAIL** — exact cargo-deny executable is unavailable (pin ${PIN})"
    exit 1
  fi
  resolved_deny_bin="$(readlink -f -- "${DENY_BIN}")"
  if [[ "$(dirname -- "${resolved_deny_bin}")" != "${CARGO_HOME_DIR}/bin" ]]; then
    echo "ERROR: cargo-deny resolves outside the approved cargo home bin directory: ${resolved_deny_bin}" >&2
    summary "advisory: **FAIL** — cargo-deny executable identity/path is unapproved"
    exit 1
  fi
  DENY_BIN="${resolved_deny_bin}"
fi
if [[ ! -f "${DENY_BIN}" || ! -x "${DENY_BIN}" ]]; then
  echo "ERROR: injected cargo-deny executable is missing or not executable: ${DENY_BIN}" >&2
  summary "advisory: **FAIL** — injected cargo-deny executable is unavailable"
  exit 1
fi
# A decoy earlier on the caller's PATH must be an explicit failure, not a silent
# success merely because this gate happens to have a second copy in the default
# Cargo home. This also gives the negative fixture a deterministic oracle.
if [[ -z ${BLR_CHECK_DENY_TEST_BIN+x} ]]; then
  original_path="${PATH}"
  path_deny_bin=""
  IFS=: read -r -a path_entries <<<"${original_path}"
  for path_entry in "${path_entries[@]}"; do
    [[ -n "${path_entry}" ]] || path_entry="."
    candidate="${path_entry}/cargo-deny"
    if [[ -x "${candidate}" ]]; then
      path_deny_bin="$(readlink -f -- "${candidate}")"
      break
    fi
  done
  if [[ -n "${path_deny_bin}" && "${path_deny_bin}" != "${DENY_BIN}" ]]; then
    echo "ERROR: PATH resolves cargo-deny to an unapproved executable: ${path_deny_bin}" >&2
    summary "advisory: **FAIL** — ambient cargo-deny PATH shadowing rejected"
    exit 1
  fi
fi
# Keep helper resolution deterministic for cargo-deny's child processes too.
export PATH="${CARGO_HOME_DIR}/bin:/usr/local/bin:/usr/bin:/bin"
# cargo-deny runs `cargo metadata`, which spawns rustc through any configured wrapper.
export RUSTC_WRAPPER="" RUSTC_WORKSPACE_WRAPPER=""
ACTUAL="$("${DENY_BIN}" --version)"
if [[ "${ACTUAL}" != "cargo-deny ${PIN}" ]]; then
  echo "ERROR: cargo-deny version mismatch: installed '${ACTUAL}', repository pin '${PIN}'." >&2
  echo "  Install the pinned version: cargo install cargo-deny --locked --version ${PIN}" >&2
  summary "advisory: **FAIL** — cargo-deny version mismatch (installed '${ACTUAL}', pin ${PIN})"
  exit 1
fi

# --- Negative self-test ------------------------------------------------------------
if [[ "${MODE}" == "negative" ]]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' EXIT

  # 0. Colorized verdicts must still read as a clean pass. CI sets CARGO_TERM_COLOR=always
  #    repository-wide, and before 2026-08-18 the oracle matched the raw bytes, so a fully green
  #    cargo-deny run was reported as "missing 'advisories ok' verdict" and the job failed. This
  #    fixture pins the parse; it needs no cargo run.
  printf 'advisories \033[32mok\033[0m, bans \033[32mok\033[0m, licenses \033[32mok\033[0m, sources \033[32mok\033[0m\n' \
    >"${tmp}/out_colored.txt"
  echo "== negative self-test 0/3: colorized verdicts still parse as a clean pass =="
  if ! reason="$(oracle 0 "${tmp}/out_colored.txt" advisories bans licenses sources)"; then
    echo "ERROR: oracle rejected a fully green colorized run (${reason}) — the gate would" >&2
    echo "  fail under CARGO_TERM_COLOR=always even when cargo-deny is clean." >&2
    exit 1
  fi
  echo "negative self-test 0/3 OK: ANSI-colored verdicts parse."

  # 1. Broken database SOURCE: an unfetchable db-url (fresh temp db-path forces a
  #    fetch; DNS/connection failure either way) must leave the oracle red.
  cat >"${tmp}/deny_broken_source.toml" <<EOF
[advisories]
version = 2
db-path = "${tmp}/advisory-db"
db-urls = ["https://invalid.invalid/rustsec/advisory-db"]
EOF
  echo "== negative self-test 1/3: advisories check against an unfetchable database source =="
  rc=0
  "${DENY_BIN}" --color never --config "${tmp}/deny_broken_source.toml" check advisories \
    >"${tmp}/out_source.txt" 2>&1 || rc=$?
  sed 's/^/  | /' "${tmp}/out_source.txt"
  if reason="$(oracle "${rc}" "${tmp}/out_source.txt" advisories)"; then
    echo "ERROR: oracle reported a clean pass for an unfetchable advisory-database" >&2
    echo "  source — do not trust the advisory gate." >&2
    exit 1
  fi
  echo "negative self-test 1/3 OK: oracle red (${reason}; cargo-deny exit ${rc})."

  # 2. Broken database RECORD (the 0.18.2 failure shape: a record the parser cannot
  #    read): corrupt one advisory's TOML front matter in a COPY of the local cache
  #    and load it offline. cargo-deny 0.20.2 downgrades this to a WARN + `advisories
  #    ok` + exit 0 — the oracle must catch it anyway. The real cache is never
  #    written.
  cache="${CARGO_HOME_DIR}/advisory-dbs"
  if [[ ! -d "${cache}" ]]; then
    echo "ERROR: no local advisory-db cache at ${cache}; run 'scripts/check_deny.sh' (positive mode) first" >&2
    exit 1
  fi
  cp -a "${cache}" "${tmp}/advisory-dbs-copy"
  victim="$(find "${tmp}/advisory-dbs-copy" -name 'RUSTSEC-*.md' -type f -print -quit)"
  if [[ -z "${victim}" ]]; then
    echo "ERROR: no advisory records found in the cache copy (${tmp}/advisory-dbs-copy)" >&2
    exit 1
  fi
  # shellcheck disable=SC2016  # the format string is deliberately literal: this writes broken
  # TOML into an advisory record, so nothing in it may expand.
  printf '```toml\nid = this is not valid TOML {{\n```\n' >"${victim}"
  cat >"${tmp}/deny_broken_record.toml" <<EOF
[advisories]
version = 2
db-path = "${tmp}/advisory-dbs-copy"
EOF
  echo "== negative self-test 2/3: advisories check against a corrupted database record =="
  echo "  (corrupted copy of: ${victim#"${tmp}"/advisory-dbs-copy/})"
  rc=0
  "${DENY_BIN}" --color never --offline --config "${tmp}/deny_broken_record.toml" check advisories \
    >"${tmp}/out_record.txt" 2>&1 || rc=$?
  sed 's/^/  | /' "${tmp}/out_record.txt"
  if reason="$(oracle "${rc}" "${tmp}/out_record.txt" advisories)"; then
    echo "ERROR: oracle reported a clean pass for a corrupted advisory record" >&2
    echo "  (cargo-deny exit ${rc}) — the parser blindspot is open; do not trust the" >&2
    echo "  advisory gate." >&2
    exit 1
  fi
  echo "negative self-test 2/3 OK: oracle red (${reason}; cargo-deny exit ${rc})."
  echo "negative self-test OK: source and record failures both leave the oracle red."
  exit 0
fi

# --- Positive gate -----------------------------------------------------------------
out="$(mktemp)"
trap 'rm -f "${out}"' EXIT
rc=0
# The direct invocation below is the pinned equivalent of:
#   cargo deny check advisories bans licenses sources
deny_args=(--color never)
if [[ ${MANIFEST_SEEN} -eq 1 ]]; then
  deny_args+=(--manifest-path "${MANIFEST_PATH}" --config "${REPO_ROOT}/deny.toml")
fi
"${DENY_BIN}" "${deny_args[@]}" check advisories bans licenses sources >"${out}" 2>&1 || rc=$?
cat "${out}"

if ! reason="$(oracle "${rc}" "${out}" advisories bans licenses sources)"; then
  echo "advisory gate: FAIL — ${reason} (cargo-deny ${PIN})" >&2
  summary "advisory: **FAIL** — ${reason} (cargo-deny ${PIN})"
  exit 1
fi

echo "advisory gate: PASS — cargo-deny ${PIN}; advisories/bans/licenses/sources ok; exit 0; no parser/database failure text"
summary "advisory: **PASS** — cargo-deny ${PIN} pinned; advisories/bans/licenses/sources ok (exit 0, no parser/database failure text)"
