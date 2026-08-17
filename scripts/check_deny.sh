#!/usr/bin/env bash
#
# Advisory gate oracle: run the repository-pinned cargo-deny with a verdict
# that cannot render a parser/database failure as green.
#
# The pinned version is single-sourced from `CARGO_DENY_VERSION` in
# `.github/workflows/rust.yml` (the CI `deny` job installs exactly that version via
# taiki-e/install-action; run the same version locally, e.g.
# `cargo install cargo-deny --locked --version <pin>`). Rationale: during the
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
#   scripts/check_deny.sh --expect-parse-failure
#       Negative self-test, two demonstrations (temp dirs only; the real deny.toml and
#       the real advisory-db cache are never written):
#         1. broken database SOURCE: an unfetchable db-url — cargo-deny itself exits
#            nonzero and the oracle is red;
#         2. broken database RECORD: a corrupted advisory in a COPY of the local
#            advisory-db cache — cargo-deny 0.20.2 exits 0 with a WARN, and the
#            oracle must STILL be red (the 0.18.2 blindspot, closed).
#       Requires a populated local advisory-db cache (run the positive mode first).
#
# When GITHUB_STEP_SUMMARY is set, a distinct `advisory: PASS/FAIL` row is appended.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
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
oracle() {
  local rc="$1" out="$2"
  shift 2
  if [[ ${rc} -ne 0 ]]; then
    echo "cargo deny exited ${rc}"
    return 1
  fi
  # A clean pass must carry every requested per-check verdict; a check that died
  # before evaluation (e.g. an advisory-database parse failure) cannot print its `ok`.
  local check
  for check in "$@"; do
    if ! grep -q "${check} ok" "${out}"; then
      echo "missing '${check} ok' verdict despite exit 0"
      return 1
    fi
  done
  if grep -Eiq "${PARSE_FAILURE_MARKERS}" "${out}"; then
    echo "parser/database failure text present despite exit 0"
    return 1
  fi
  return 0
}

MODE="positive"
if [[ $# -gt 0 ]]; then
  case "$1" in
    --expect-parse-failure) MODE="negative" ;;
    *)
      echo "ERROR: unknown argument: $1 (usage: $0 [--expect-parse-failure])" >&2
      exit 2
      ;;
  esac
fi

# --- Pin assertion -----------------------------------------------------------------
PIN="$(sed -n 's/^[[:space:]]*CARGO_DENY_VERSION:[[:space:]]*"\([0-9][0-9.]*\)".*$/\1/p' \
  "${REPO_ROOT}/.github/workflows/rust.yml" | head -n 1)"
if [[ -z "${PIN}" ]]; then
  echo "ERROR: CARGO_DENY_VERSION pin not found in .github/workflows/rust.yml" >&2
  summary "advisory: **FAIL** — cargo-deny pin missing from rust.yml"
  exit 1
fi
ACTUAL="$(cargo deny --version)"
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

  # 1. Broken database SOURCE: an unfetchable db-url (fresh temp db-path forces a
  #    fetch; DNS/connection failure either way) must leave the oracle red.
  cat >"${tmp}/deny_broken_source.toml" <<EOF
[advisories]
version = 2
db-path = "${tmp}/advisory-db"
db-urls = ["https://invalid.invalid/rustsec/advisory-db"]
EOF
  echo "== negative self-test 1/2: advisories check against an unfetchable database source =="
  rc=0
  cargo deny --config "${tmp}/deny_broken_source.toml" check advisories \
    >"${tmp}/out_source.txt" 2>&1 || rc=$?
  sed 's/^/  | /' "${tmp}/out_source.txt"
  if reason="$(oracle "${rc}" "${tmp}/out_source.txt" advisories)"; then
    echo "ERROR: oracle reported a clean pass for an unfetchable advisory-database" >&2
    echo "  source — do not trust the advisory gate." >&2
    exit 1
  fi
  echo "negative self-test 1/2 OK: oracle red (${reason}; cargo-deny exit ${rc})."

  # 2. Broken database RECORD (the 0.18.2 failure shape: a record the parser cannot
  #    read): corrupt one advisory's TOML front matter in a COPY of the local cache
  #    and load it offline. cargo-deny 0.20.2 downgrades this to a WARN + `advisories
  #    ok` + exit 0 — the oracle must catch it anyway. The real cache is never
  #    written.
  cache="${CARGO_HOME:-${HOME}/.cargo}/advisory-dbs"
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
  printf '```toml\nid = this is not valid TOML {{\n```\n' >"${victim}"
  cat >"${tmp}/deny_broken_record.toml" <<EOF
[advisories]
version = 2
db-path = "${tmp}/advisory-dbs-copy"
EOF
  echo "== negative self-test 2/2: advisories check against a corrupted database record =="
  echo "  (corrupted copy of: ${victim#"${tmp}"/advisory-dbs-copy/})"
  rc=0
  cargo deny --offline --config "${tmp}/deny_broken_record.toml" check advisories \
    >"${tmp}/out_record.txt" 2>&1 || rc=$?
  sed 's/^/  | /' "${tmp}/out_record.txt"
  if reason="$(oracle "${rc}" "${tmp}/out_record.txt" advisories)"; then
    echo "ERROR: oracle reported a clean pass for a corrupted advisory record" >&2
    echo "  (cargo-deny exit ${rc}) — the parser blindspot is open; do not trust the" >&2
    echo "  advisory gate." >&2
    exit 1
  fi
  echo "negative self-test 2/2 OK: oracle red (${reason}; cargo-deny exit ${rc})."
  echo "negative self-test OK: source and record failures both leave the oracle red."
  exit 0
fi

# --- Positive gate -----------------------------------------------------------------
out="$(mktemp)"
trap 'rm -f "${out}"' EXIT
rc=0
cargo deny check advisories bans licenses sources >"${out}" 2>&1 || rc=$?
cat "${out}"

if ! reason="$(oracle "${rc}" "${out}" advisories bans licenses sources)"; then
  echo "advisory gate: FAIL — ${reason} (cargo-deny ${PIN})" >&2
  summary "advisory: **FAIL** — ${reason} (cargo-deny ${PIN})"
  exit 1
fi

echo "advisory gate: PASS — cargo-deny ${PIN}; advisories/bans/licenses/sources ok; exit 0; no parser/database failure text"
summary "advisory: **PASS** — cargo-deny ${PIN} pinned; advisories/bans/licenses/sources ok (exit 0, no parser/database failure text)"
