#!/usr/bin/env bash
#
# Run the `#[ignore]`d live `bpy` integration suite, ONE test per process.
#
# Why one process per test: an embedded `bpy` binds to a single OS thread for its
# whole lifetime, but Rust's libtest hands every `#[test]` a *fresh* thread. A
# multi-test binary executed under a single `cargo test -- --ignored` process
# therefore cannot pass once bpy has been initialised on the first test's thread.
# So every ignored test is invoked in its own `cargo test` process (a binary that
# holds a single ignored test simply runs one process).
#
# Test binaries are DISCOVERED from `crates/blr/tests/*.rs` — there is deliberately no
# hardcoded allow-list, so a newly added test file is covered automatically. A
# binary with no ignored tests (pure unit/smoke files) is skipped with a visible
# note. To make "no ignored tests" unambiguous (vs. a binary that failed to
# compile and enumerated nothing), all test binaries are compiled up front; a
# compile failure aborts the whole run before enumeration.
#
# Non-aborting triage variant: `run_live_tests.sh` stays the fail-fast gate; this
# script collects every failure instead of aborting on the first one, so a full
# triage pass can be done from one run. Its LIVE SUMMARY block reports per-test
# wall-time and a per-binary category breakdown.
#
# Quarantine: binaries listed in scripts/live_quarantine.txt (upstream-broken tests
# with a documented reason + reproduction) are skipped with a visible note; a stale
# quarantine entry is a HARD error (see scripts/live_quarantine.lib.sh).
#
# Usage: collect_live_tests.sh [--only <test_binary>]...
#   --only  restrict the run to the named test binaries (bounded triage; the full
#           unfiltered run remains the reference triage pass).
set -uo pipefail

# Anchor to the repo root regardless of the caller's CWD.
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}" || exit 1

# shellcheck source=scripts/live_quarantine.lib.sh
source "${REPO_ROOT}/scripts/live_quarantine.lib.sh"
blr_load_quarantine "${REPO_ROOT}" || exit 1

ONLY=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --only)
      [[ $# -ge 2 ]] || { echo "ERROR: --only requires a test-binary name" >&2; exit 2; }
      ONLY+=("$2")
      shift 2
      ;;
    *)
      echo "ERROR: unknown argument: $1 (usage: $0 [--only <test_binary>]...)" >&2
      exit 2
      ;;
  esac
done
if [[ ${#ONLY[@]} -gt 0 ]]; then
  echo "NOTE: --only filter active (${ONLY[*]}) — bounded triage run, NOT the full live suite."
fi
SELECTED_MATCHED=0

# Return 0 when $1 is covered by the --only filter (or no filter is active).
selected() {
  [[ ${#ONLY[@]} -eq 0 ]] && return 0
  local o
  for o in "${ONLY[@]}"; do
    [[ "${o}" == "$1" ]] && return 0
  done
  return 1
}

FAILED=()
PASSED=()
QUARANTINED=()
TIMINGS=() # "<seconds> <pkg>::<bin>::<test>" rows for the timing table
# Per-binary category aggregation (insertion-ordered via BIN_ORDER).
declare -A BIN_PASS=() BIN_FAIL=() BIN_SECS=()
BIN_ORDER=()

bin_seen() {
  local key="$1"
  if [[ -z "${BIN_PASS[${key}]:-}" && -z "${BIN_FAIL[${key}]:-}" ]]; then
    BIN_ORDER+=("${key}")
    BIN_PASS[${key}]=0
    BIN_FAIL[${key}]=0
    BIN_SECS[${key}]=0
  fi
}

# Run every ignored test in test binary $2 of package $1, one process per test.
run_bin() {
  local pkg="$1" bin="$2" key="$1::$2"
  # `lib` selects the package unit-test target (ignored live tests under src/);
  # anything else is a tests/*.rs integration binary.
  local target=(--test "${bin}")
  [[ "${bin}" == "lib" ]] && target=(--lib)
  local names=()
  # Enumerate the ignored test names. `--list` lines look like `tests::foo: test`;
  # strip the trailing `: test` to get the exact filter. Compilation already
  # succeeded (see the up-front --no-run), so an empty list means the binary
  # genuinely has no ignored tests, not that it failed to build.
  # Capture `--list` output separately so its exit status is checked: this script has no
  # `set -e`, so an unchecked enumeration failure would otherwise fall through to the
  # empty-`names` branch and masquerade as "no ignored tests". The `if !` guard checks the
  # exit status explicitly so the failure is recorded instead of silently dropped.
  local list_output
  if ! list_output="$(cargo test -p "${pkg}" --features python "${target[@]}" -- --ignored --list 2>/dev/null)"; then
    echo "!! live suite: ${pkg}::${bin} — failed to enumerate ignored tests" >&2
    bin_seen "${key}"
    BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
    FAILED+=("${pkg}::${bin} (enumeration)")
    return 0
  fi
  mapfile -t names < <(printf '%s\n' "${list_output}" | sed -n 's/: test$//p')
  if [[ ${#names[@]} -eq 0 ]]; then
    echo "== live suite: ${pkg}::${bin} — no ignored tests, skipping =="
    return 0
  fi
  echo "== live suite: ${pkg}::${bin} (${#names[@]} ignored test(s), one process per test) =="
  bin_seen "${key}"
  local name t0 t1 dt
  for name in "${names[@]}"; do
    echo "-- ${bin}::${name}"
    t0="${EPOCHREALTIME}"
    if ! cargo test -p "${pkg}" --features python "${target[@]}" -- --ignored --exact "${name}"; then
      t1="${EPOCHREALTIME}"
      FAILED+=("${pkg}::${bin}::${name}")
      BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
    else
      t1="${EPOCHREALTIME}"
      PASSED+=("${pkg}::${bin}::${name}")
      BIN_PASS[${key}]=$((BIN_PASS[${key}] + 1))
    fi
    dt="$(awk -v a="${t0}" -v b="${t1}" 'BEGIN{printf "%.1f", b - a}')"
    BIN_SECS[${key}]="$(awk -v s="${BIN_SECS[${key}]}" -v d="${dt}" 'BEGIN{printf "%.1f", s + d}')"
    TIMINGS+=("${dt} ${pkg}::${bin}::${name}")
    echo "   ${bin}::${name} took ${dt}s"
  done
}

# Compile every live test binary up front so an empty enumeration below can only
# mean "no ignored tests", never "failed to compile".
echo "== live suite: compiling all test binaries =="
if ! cargo test -p blr --features python --no-run; then
  echo "up-front compile failed (blr) — aborting before enumeration" >&2
  exit 1
fi
if ! cargo test -p blr_sys --features python --no-run; then
  echo "up-front compile failed (blr_sys) — aborting before enumeration" >&2
  exit 1
fi

# blr crate: discover and run every integration-test binary.
shopt -s nullglob
found_any=false
for path in crates/blr/tests/*.rs; do
  found_any=true
  bin="$(basename "${path}" .rs)"
  selected "${bin}" || continue
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  if blr_is_quarantined "${bin}"; then
    echo "== live suite: blr::${bin} — SKIPPED (quarantined; reason + upstream repro in scripts/live_quarantine.txt) =="
    QUARANTINED+=("blr::${bin}")
    continue
  fi
  run_bin blr "${bin}"
done
if [[ "${found_any}" != true ]]; then
  echo "ERROR: no test files found under crates/blr/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

# Lib-target ignored tests (unit live tests under crates/blr/src) are invisible to the
# tests/*.rs discovery above; enumerate the package unit-test target explicitly.
if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr lib
fi

# blr_sys crate: discover and run every integration-test binary the same way as `blr`
# (the `runtime_bpy` generated-bindings-vs-real-`bpy` proof lives here, not in `blr`).
# The embed-nopie knob in `crates/blr_sys/build.rs` covers the whole package build, so any
# blr_sys live test links the same way; a host-only file (e.g. the drift test)
# enumerates no ignored tests and is skipped with a visible note.
found_any_sys=false
for path in crates/blr_sys/tests/*.rs; do
  found_any_sys=true
  bin="$(basename "${path}" .rs)"
  selected "${bin}" || continue
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  if blr_is_quarantined "${bin}"; then
    echo "== live suite: blr_sys::${bin} — SKIPPED (quarantined; reason + upstream repro in scripts/live_quarantine.txt) =="
    QUARANTINED+=("blr_sys::${bin}")
    continue
  fi
  run_bin blr_sys "${bin}"
done
if [[ "${found_any_sys}" != true ]]; then
  echo "ERROR: no test files found under crates/blr_sys/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr_sys lib
fi

if [[ ${#ONLY[@]} -gt 0 && ${SELECTED_MATCHED} -eq 0 ]]; then
  echo "ERROR: --only filter (${ONLY[*]}) matched no test binary" >&2
  exit 1
fi

printf 'LIVE SUMMARY: %d passed, %d failed, %d quarantined\n' \
  "${#PASSED[@]}" "${#FAILED[@]}" "${#QUARANTINED[@]}"
if [[ ${#BIN_ORDER[@]} -gt 0 ]]; then
  echo 'LIVE CATEGORY SUMMARY (per test binary: passed/failed/wall-time):'
  for key in "${BIN_ORDER[@]}"; do
    printf '  %-40s %3d passed, %3d failed, %8.1fs\n' \
      "${key}" "${BIN_PASS[${key}]}" "${BIN_FAIL[${key}]}" "${BIN_SECS[${key}]}"
  done
fi
if [[ ${#TIMINGS[@]} -gt 0 ]]; then
  echo 'LIVE TIMING (per test, wall-clock seconds, slowest first):'
  printf '%s\n' "${TIMINGS[@]}" | sort -rn | awk '{printf "  %8.1fs  %s\n", $1, $2}'
fi
for t in "${QUARANTINED[@]:-}"; do
  [[ -n "${t}" ]] && printf 'QUARANTINED: %s (see scripts/live_quarantine.txt)\n' "${t}"
done
for t in "${FAILED[@]:-}"; do
  [[ -n "${t}" ]] && printf 'FAILED: %s\n' "${t}"
done
exit "${#FAILED[@]}"
