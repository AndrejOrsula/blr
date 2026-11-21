#!/usr/bin/env bash
#
# MEM-01 measurement harness (Docker-only, investigation-only — produces numbers and a
# rule-based classification without changing maintained source).
#
# Blender's guarded allocator reports "Not freed memory blocks: N, total unfreed
# memory X MB" on process exit. This harness measures that residue across a fixed case
# matrix so it can be attributed BEFORE anyone calls it a leak:
#
#   bpy_floor   `import bpy` + immediate exit (pure bpy floor; no blr code)
#   session     blr `BlenderSession::initialize()` + teardown (process exit)
#   bmesh       session + BMesh create/close
#   evaluated   session + cube + evaluated-mesh acquire/close
#
# Per case: N fresh subprocess runs (default 5) parsed into unfreed (count, bytes)
# min/median/max. Growth probe: the blr cases repeat their core operation 1x/10x/100x
# inside ONE process (for `session`, whose initialize/teardown is process-lifetime and
# cannot repeat in-process, the repeatable core operation is owner-checked Python
# access acquisition via `with_python`).
#
# Classification rule:
#   `blr-attributable retention` iff the case median exceeds the bpy floor beyond the
#   floor's observed spread (median > floor max, for count or bytes) AND the growth
#   probe is positive (100x > 1x); otherwise `Blender shutdown residue`.
#
# The blr workloads use a tiny probe crate generated outside the repository tree
# (path-dependency on crates/blr). Build artifacts use CARGO_TARGET_DIR when set,
# otherwise the repository's target directory. Maintained source is not modified.
#
# Usage (inside the repository's Docker bpy image only):
#   bash scripts/measure_unfreed.sh [--runs N] [--out DIR]
# `DIR` must be a new path outside the repository; its parent must already exist.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=./scripts/measure_unfreed_output.lib.sh
source "${SCRIPT_DIR}/measure_unfreed_output.lib.sh"

RUNS=5
OUT=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --runs)
      [[ $# -ge 2 ]] || { echo "ERROR: --runs requires a number" >&2; exit 2; }
      RUNS="$2"; shift 2 ;;
    --out)
      [[ $# -ge 2 ]] || { echo "ERROR: --out requires a directory" >&2; exit 2; }
      OUT="$2"; shift 2 ;;
    *)
      echo "ERROR: unknown argument: $1 (usage: $0 [--runs N] [--out DIR])" >&2
      exit 2 ;;
  esac
done
[[ "${RUNS}" =~ ^[1-9][0-9]*$ ]] || { echo "ERROR: --runs must be a positive integer" >&2; exit 2; }

# Docker-only guard: the workloads need the image's embedded Blender python + bpy.
if [[ ! -d /opt/bpy || ! -x "${PYO3_PYTHON:-/nonexistent}" ]]; then
  echo "ERROR: MEM-01 measurement runs only inside the blr Docker bpy image" >&2
  echo "  (expects /opt/bpy and an executable \$PYO3_PYTHON; see the top-level Dockerfile)" >&2
  exit 1
fi

OUT="$(blr_mem01_prepare_output "${REPO_ROOT}" "${OUT}")"
echo "MEM-01: raw logs under ${OUT}"

# ---- Generated probe crate (outside the repository tree) ---------------------------
PROBE_DIR="${OUT}/probe_src"
mkdir -p "${PROBE_DIR}/src"

cat >"${PROBE_DIR}/Cargo.toml" <<EOF
[package]
name = "blr_mem_probe"
version = "0.0.0"
edition = "2021"
publish = false

[dependencies]
blr = { path = "${REPO_ROOT}/crates/blr", features = ["python"] }

[workspace]
EOF

# Mirrors crates/blr/build.rs: link the probe binary non-PIE against the image's
# non-PIC static libpython (cargo link-args do not propagate across crates).
# The generated parser accepts only exact BLR_SYS_EMBED_NOPIE values 0 and 1;
# variable presence alone is not truthy. Keep it in lockstep with both build scripts.
cat >"${PROBE_DIR}/build.rs" <<'EOF'
use std::env;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=BLR_SYS_PYLIB_DIR");
    println!("cargo:rerun-if-env-changed=BLR_SYS_EMBED_NOPIE");
    let embed_nopie = match env::var("BLR_SYS_EMBED_NOPIE") {
        Ok(value) => parse_embed_nopie(Some(&value)).unwrap_or_else(|error| panic!("{}", error)),
        Err(env::VarError::NotPresent) => parse_embed_nopie(None).expect("unset is valid"),
        Err(env::VarError::NotUnicode(_)) => {
            panic!("BLR_SYS_EMBED_NOPIE must be `0` or `1`, not non-Unicode data")
        }
    };
    if !embed_nopie {
        return;
    }
    if let Some(lib_dir) = env::var_os("BLR_SYS_PYLIB_DIR") {
        println!(
            "cargo:rustc-link-search=native={}",
            Path::new(&lib_dir).display()
        );
    }
    println!("cargo:rustc-link-arg=-no-pie");
    println!("cargo:rustc-link-arg=-Wl,--export-dynamic");
    for lib in ["pthread", "dl", "util", "m"] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
}

fn parse_embed_nopie(value: Option<&str>) -> Result<bool, String> {
    match value {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        Some(other) => Err(format!(
            "BLR_SYS_EMBED_NOPIE must be `0` or `1`, got {other:?}"
        )),
    }
}
EOF

cat >"${PROBE_DIR}/src/main.rs" <<'EOF'
//! MEM-01 probe (generated by scripts/measure_unfreed.sh; investigation-only).
//!
//! `blr_mem_probe <session|bmesh|evaluated> <reps>` — initialize a blr session, run
//! the case's core operation `reps` times in THIS process, exit cleanly, and let
//! Blender's guarded allocator print its unfreed-blocks report on the way out.
use blr::prelude::*;
use blr::Object;

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().expect("usage: blr_mem_probe <mode> <reps>");
    let reps: usize = args
        .next()
        .expect("usage: blr_mem_probe <mode> <reps>")
        .parse()
        .expect("reps must be a positive integer");

    let session = BlenderSession::initialize().expect("BlenderSession::initialize");
    match mode.as_str() {
        // Core op: owner-checked Python access acquisition. Session
        // initialize/teardown itself is process-lifetime and cannot repeat here.
        "session" => {
            for _ in 0..reps {
                session.with_python(|_access| Ok(())).expect("with_python");
            }
        }
        // Core op: BMesh create + close.
        "bmesh" => {
            session
                .with_python(|access| {
                    for _ in 0..reps {
                        let mut bmesh = BMesh::try_new(access)?;
                        bmesh.close(access)?;
                    }
                    Ok(())
                })
                .expect("bmesh create/close loop");
        }
        // Core op: evaluated-mesh acquire + close (one cube + depsgraph as fixture).
        "evaluated" => {
            session
                .with_python(|access| {
                    let py = access.raw_python();
                    let cube = Object::try_new_mesh_primitive_cube(
                        access,
                        2.0,
                        PrimitiveUvs::Generate,
                        [0.0; 3],
                        [0.0; 3],
                        [1.0; 3],
                    )?;
                    let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
                    for _ in 0..reps {
                        let mut evaluated = cube.evaluated_mesh(access, &depsgraph)?;
                        evaluated.close(access)?;
                    }
                    Ok(())
                })
                .expect("evaluated acquire/close loop");
        }
        other => {
            eprintln!("unknown mode: {other} (expected session|bmesh|evaluated)");
            std::process::exit(2);
        }
    }
    println!("PROBE_OK mode={mode} reps={reps}");
}
EOF

# Reuse the workspace target dir so blr/blr_sys artifacts from the container's compile
# step are shared instead of rebuilt.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
"${PYO3_PYTHON}" "${SCRIPT_DIR}/measure_unfreed_lock.py" prepare \
  "${REPO_ROOT}/Cargo.lock" "${PROBE_DIR}/Cargo.toml"
echo "MEM-01 root lock SHA-256: $(sha256sum "${REPO_ROOT}/Cargo.lock" | awk '{print $1}')"
echo "MEM-01 probe lock SHA-256: $(sha256sum "${PROBE_DIR}/Cargo.lock" | awk '{print $1}')"
echo "MEM-01: building probe (target dir: ${CARGO_TARGET_DIR})"
"${PYO3_PYTHON}" "${SCRIPT_DIR}/measure_unfreed_lock.py" build "${PROBE_DIR}/Cargo.toml"
PROBE_BIN="${CARGO_TARGET_DIR}/debug/blr_mem_probe"
[[ -x "${PROBE_BIN}" ]] || { echo "ERROR: probe binary missing at ${PROBE_BIN}" >&2; exit 1; }

# ---- Measurement helpers -----------------------------------------------------------

# Run one workload subprocess; log all output; print "count bytes" parsed from the
# complete guarded-allocator report. Success requires exit 0 and the workload's exact
# completion marker (printed after its core operation). Only a completed run without a
# report means zero; a run without the marker fails with parser status 3, and a
# malformed or repeated report fails with parser status 2.
run_once() {
  local log="$1" marker="$2"; shift 2
  local rc=0
  "$@" >"${log}" 2>&1 || rc=$?
  if [[ ${rc} -ne 0 ]]; then
    echo "ERROR: workload failed (exit ${rc}): $* — see ${log}" >&2
    return "${rc}"
  fi
  LC_ALL=C awk -v marker="${marker}" -f "${SCRIPT_DIR}/measure_unfreed_parse.awk" "${log}"
}

# Median of newline-separated integers on stdin (even N: mean of the two middles).
median() {
  sort -n | awk '{ a[NR] = $1 } END {
    if (NR == 0) { print 0; exit }
    if (NR % 2) print a[(NR + 1) / 2]
    else printf "%d\n", (a[NR / 2] + a[NR / 2 + 1]) / 2
  }'
}

# Sets WORKLOAD (argv array) and WORKLOAD_MARKER (its exact completion line) for a case;
# quoting-safe (never string-splatted). The probe prints the same marker after its loop.
workload() {
  local case="$1" reps="$2"
  WORKLOAD_MARKER="PROBE_OK mode=${case} reps=${reps}"
  case "${case}" in
    bpy_floor)
      WORKLOAD=("${PYO3_PYTHON}" -c "import bpy; print('${WORKLOAD_MARKER}', flush=True)") ;;
    session | bmesh | evaluated) WORKLOAD=("${PROBE_BIN}" "${case}" "${reps}") ;;
    *) echo "ERROR: unknown case ${case}" >&2; exit 1 ;;
  esac
}

CASES=(bpy_floor session bmesh evaluated)
declare -A CNT_MIN CNT_MED CNT_MAX BYT_MIN BYT_MED BYT_MAX
declare -A G1_CNT G1_BYT G10_CNT G10_BYT G100_CNT G100_BYT

# ---- Baseline: N fresh subprocesses per case (core op x1) --------------------------
for case in "${CASES[@]}"; do
  echo "MEM-01: baseline ${case} (${RUNS} fresh runs)"
  counts=()
  bytes=()
  workload "${case}" 1
  for i in $(seq 1 "${RUNS}"); do
    if metrics=$(run_once "${OUT}/${case}_run${i}.log" "${WORKLOAD_MARKER}" "${WORKLOAD[@]}"); then
      read -r c b <<<"${metrics}"
    else
      exit "$?"
    fi
    counts+=("${c}")
    bytes+=("${b}")
    echo "  run ${i}: count=${c} bytes=${b}"
  done
  CNT_MIN[${case}]="$(printf '%s\n' "${counts[@]}" | sort -n | head -n 1)"
  CNT_MAX[${case}]="$(printf '%s\n' "${counts[@]}" | sort -n | tail -n 1)"
  CNT_MED[${case}]="$(printf '%s\n' "${counts[@]}" | median)"
  BYT_MIN[${case}]="$(printf '%s\n' "${bytes[@]}" | sort -n | head -n 1)"
  BYT_MAX[${case}]="$(printf '%s\n' "${bytes[@]}" | sort -n | tail -n 1)"
  BYT_MED[${case}]="$(printf '%s\n' "${bytes[@]}" | median)"
done

# ---- Growth probe: core op x1 / x10 / x100 in ONE process --------------------------
for case in session bmesh evaluated; do
  echo "MEM-01: growth ${case} (1x/10x/100x in one process)"
  for reps in 1 10 100; do
    workload "${case}" "${reps}"
    if metrics=$(run_once "${OUT}/${case}_growth${reps}.log" "${WORKLOAD_MARKER}" "${WORKLOAD[@]}"); then
      read -r c b <<<"${metrics}"
    else
      exit "$?"
    fi
    case "${reps}" in
      1) G1_CNT[${case}]="${c}"; G1_BYT[${case}]="${b}" ;;
      10) G10_CNT[${case}]="${c}"; G10_BYT[${case}]="${b}" ;;
      100) G100_CNT[${case}]="${c}"; G100_BYT[${case}]="${b}" ;;
    esac
    echo "  reps=${reps}: count=${c} bytes=${b}"
  done
done

# ---- Report ------------------------------------------------------------------------
echo
echo "MEM-01 BASELINE (N=${RUNS} fresh subprocesses per case; unfreed blocks at exit)"
printf '%-11s %25s %35s\n' "case" "count min/med/max" "bytes min/med/max"
for case in "${CASES[@]}"; do
  printf '%-11s %25s %35s\n' "${case}" \
    "${CNT_MIN[${case}]}/${CNT_MED[${case}]}/${CNT_MAX[${case}]}" \
    "${BYT_MIN[${case}]}/${BYT_MED[${case}]}/${BYT_MAX[${case}]}"
done
echo
echo "MEM-01 GROWTH (single process, core operation x1/x10/x100; count|bytes)"
printf '%-11s %20s %20s %20s\n' "case" "x1" "x10" "x100"
for case in session bmesh evaluated; do
  printf '%-11s %20s %20s %20s\n' "${case}" "${G1_CNT[${case}]}|${G1_BYT[${case}]}" \
    "${G10_CNT[${case}]}|${G10_BYT[${case}]}" "${G100_CNT[${case}]}|${G100_BYT[${case}]}"
done
echo
echo "MEM-01 CLASSIFICATION (retention iff median beyond floor spread AND growth positive)"
echo "  floor spread: count ${CNT_MIN[bpy_floor]}..${CNT_MAX[bpy_floor]}, bytes ${BYT_MIN[bpy_floor]}..${BYT_MAX[bpy_floor]}"
for case in session bmesh evaluated; do
  exceeds="no"
  if [[ ${CNT_MED[${case}]} -gt ${CNT_MAX[bpy_floor]} || ${BYT_MED[${case}]} -gt ${BYT_MAX[bpy_floor]} ]]; then
    exceeds="yes"
  fi
  growth="no"
  if [[ ${G100_CNT[${case}]} -gt ${G1_CNT[${case}]} || ${G100_BYT[${case}]} -gt ${G1_BYT[${case}]} ]]; then
    growth="yes"
  fi
  if [[ "${exceeds}" == "yes" && "${growth}" == "yes" ]]; then
    verdict="blr-attributable retention"
  else
    verdict="Blender shutdown residue"
  fi
  printf '  %-11s exceeds-floor=%-3s growth-positive=%-3s => %s\n' \
    "${case}" "${exceeds}" "${growth}" "${verdict}"
done
echo
echo "MEM-01: done (raw logs: ${OUT})"
