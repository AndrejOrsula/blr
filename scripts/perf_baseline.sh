#!/usr/bin/env bash
# Driver for the `BLR-PERF-*` measurement program.
#
# This script is NOT a gate. No workflow, hook, or other script may call it: `perf_contract.rs`
# asserts that, because a measurement that can run inside a gate stops being evidence and starts
# being cost. Run it by hand and read the artifact it names.
#
# A dirty worktree is recorded as such and its artifact is diagnostic evidence only.
#
# Usage: scripts/perf_baseline.sh <perf06|perf07> [output-directory]
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"

ROW="${1:-}"
case "${ROW}" in
  perf06 | perf07) ;;
  *)
    echo "usage: $0 <perf06|perf07> [output-directory]" >&2
    exit 2
    ;;
esac

OUT_DIR="${2:-$(mktemp -d "${TMPDIR:-/tmp}/blr-perf-${ROW}.XXXXXX")}"
mkdir -p "${OUT_DIR}"

REVISION="$(git rev-parse HEAD)"
if [[ -n "$(git status --porcelain)" ]]; then
  DIRTY=1
else
  DIRTY=0
fi

# Keep the probe build out of the ordinary target directory: its RUSTFLAGS differ, so sharing one
# directory would invalidate every gate artifact on each switch.
PERF_TARGET_DIR="${PERF_TARGET_DIR:-${OUT_DIR}/target}"

{
  echo "row=${ROW}"
  echo "revision=${REVISION}"
  echo "dirty=${DIRTY}"
  echo "command=$0 ${ROW}"
  echo "profile=release"
  echo "rustc=$(rustc --version)"
  echo "cargo=$(cargo --version)"
  echo "kernel=$(uname -srm)"
  echo "cpu=$(grep -m1 '^model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ *//' || echo unknown)"
  echo "cores=$(nproc)"
  echo "generated_sha256=$(sha256sum crates/blr_sys/generated/blr.rs | cut -d' ' -f1)"
} > "${OUT_DIR}/metadata.txt"

if [[ "${DIRTY}" == "1" ]]; then
  echo "NOTE: worktree is dirty; this artifact is diagnostic evidence only, never release evidence." \
    | tee -a "${OUT_DIR}/metadata.txt"
fi

CARGO_TARGET_DIR="${PERF_TARGET_DIR}" RUSTFLAGS="--cfg blr_perf_probe" \
  cargo build --release --locked -p blr --example perf_probe \
  > "${OUT_DIR}/build.log" 2>&1

BLR_PERF_REVISION="${REVISION}" BLR_PERF_DIRTY="${DIRTY}" \
  "${PERF_TARGET_DIR}/release/examples/perf_probe" "${ROW}" \
  > "${OUT_DIR}/samples.jsonl" 2> "${OUT_DIR}/stderr.log"
STATUS=$?

echo "exit=${STATUS}" >> "${OUT_DIR}/metadata.txt"
echo "samples=$(wc -l < "${OUT_DIR}/samples.jsonl")" >> "${OUT_DIR}/metadata.txt"
echo "artifact: ${OUT_DIR}"
exit "${STATUS}"
