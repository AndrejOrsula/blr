#!/usr/bin/env bash
# Physical-GPU Blender GUI acceptance launcher. Owns a private authenticated Xvfb display, the
# inventory-checking static server and a host Chrome profile, and never touches the active display.
# See README.md for the command, exit codes and evidence layout.
set -euo pipefail
usage() {
  echo "usage: run.sh --artifact DIR --manifest-sha256 HEX --node-modules DIR --evidence DIR [acceptance options]" >&2
  exit 2
}
here=$(cd "$(dirname "$0")" && pwd)
browser=$(dirname "$here")
artifact="" manifest_sha="" modules="" parent=""
extra=()
while [ $# -gt 0 ]; do
  case "$1" in
    --artifact) artifact=${2:?}; shift 2 ;;
    --manifest-sha256) manifest_sha=${2:?}; shift 2 ;;
    --node-modules) modules=${2:?}; shift 2 ;;
    --evidence) parent=${2:?}; shift 2 ;;
    --base | --profile) echo "run.sh owns $1" >&2; exit 2 ;;
    *) extra+=("$1"); shift ;;
  esac
done
[ -n "$artifact" ] && [ -n "$manifest_sha" ] && [ -n "$modules" ] && [ -n "$parent" ] || usage
chrome_bin=/usr/bin/google-chrome
for ((i = 0; i < ${#extra[@]}; i++)); do
  if [ "${extra[i]}" = --chrome ]; then chrome_bin=${extra[i + 1]:-$chrome_bin}; fi
done
[[ "$manifest_sha" =~ ^[0-9a-f]{64}$ ]] || { echo "--manifest-sha256 is not a SHA-256" >&2; exit 2; }
artifact=$(realpath "$artifact"); modules=$(realpath "$modules")
[ -f "$modules/playwright/index.mjs" ] || { echo "no playwright module under $modules" >&2; exit 2; }
mkdir -p "$parent"; parent=$(realpath "$parent")
case "$parent/" in "$artifact/"*) echo "evidence overlaps the artifact" >&2; exit 2 ;; esac
case "$artifact/" in "$parent/"*) echo "artifact lies inside the evidence tree" >&2; exit 2 ;; esac
actual=$(sha256sum "$artifact/artifact-manifest.json" | cut -d' ' -f1)
[ "$actual" = "$manifest_sha" ] || { echo "manifest digest mismatch: $actual" >&2; exit 2; }
ev="$parent/host-$(date -u +%Y%m%d%H%M%S)-$$"
mkdir -p "$ev/harness/gpu"
cp "$here/run.sh" "$here/acceptance.mjs" "$here/oracles.mjs" "$ev/harness/gpu/"
cp "$browser/server.mjs" "$browser/artifact-inventory.mjs" "$browser/artifact-path.mjs" "$ev/harness/"
(cd "$ev/harness" && sha256sum gpu/run.sh gpu/acceptance.mjs gpu/oracles.mjs server.mjs artifact-inventory.mjs artifact-path.mjs >SHA256SUMS)
scratch=$(mktemp -d /tmp/blr-gpu-acceptance.XXXXXX)
export XAUTHORITY="$scratch/Xauthority"
disp="" xpid="" spid=""
# shellcheck disable=SC2329 # invoked by the EXIT trap below
cleanup() {
  local rc=$? group residue=0
  set +e
  for group in $spid $xpid; do kill -TERM -- "-$group" 2>/dev/null; done
  for _ in $(seq 50); do
    { [ -n "$spid" ] && kill -0 "$spid" 2>/dev/null; } || { [ -n "$xpid" ] && kill -0 "$xpid" 2>/dev/null; } || break
    sleep 0.1
  done
  for group in $spid $xpid; do kill -KILL -- "-$group" 2>/dev/null; done
  for group in $spid $xpid; do wait "$group" 2>/dev/null; done
  # Chrome outlives a driver that dies before closing its context; stop whatever still uses the profile.
  pkill -TERM -f "$scratch/profile" 2>/dev/null
  for _ in $(seq 50); do pgrep -f "$scratch/profile" >/dev/null || break; sleep 0.1; done
  pkill -KILL -f "$scratch/profile" 2>/dev/null
  for _ in $(seq 20); do pgrep -f "$scratch/profile" >/dev/null || break; sleep 0.1; done
  rm -rf "$scratch"
  {
    echo "server_group_alive=$([ -n "$spid" ] && pgrep -g "$spid" >/dev/null && echo yes || echo no)"
    echo "xvfb_group_alive=$([ -n "$xpid" ] && pgrep -g "$xpid" >/dev/null && echo yes || echo no)"
    echo "display_socket_present=$([ -n "$disp" ] && [ -e "/tmp/.X11-unix/X$disp" ] && echo yes || echo no)"
    echo "profile_present=$([ -e "$scratch" ] && echo yes || echo no)"
    echo "chrome_profile_procs=$(pgrep -f "$scratch/profile" | wc -l)"
  } >"$ev/cleanup.txt"
  cat "$ev/cleanup.txt"
  grep -qE '=yes$|^chrome_profile_procs=[1-9]' "$ev/cleanup.txt" && residue=1
  if [ "$residue" = 1 ] && [ "$rc" = 0 ]; then echo "cleanup left residue" >&2; rc=1; fi
  # The driver's exit is recorded before cleanup; this line is the launcher's own, after it.
  echo "launcher_exit=$rc" >>"$ev/acceptance-exit.txt"
  exit "$rc"
}
trap cleanup EXIT
# Xvfb's lock file decides ownership: retry the next display when another server holds this one.
for d in $(seq 160 199); do
  if [ -e "/tmp/.X11-unix/X$d" ] || [ -e "/tmp/.X$d-lock" ]; then continue; fi
  xauth -q -f "$XAUTHORITY" add ":$d" . "$(mcookie)" 2>/dev/null
  setsid Xvfb ":$d" -screen 0 1920x1080x24 -nolisten tcp -auth "$XAUTHORITY" >>"$ev/xvfb.log" 2>&1 &
  xpid=$!
  for _ in $(seq 100); do
    kill -0 "$xpid" 2>/dev/null || break
    if [ -S "/tmp/.X11-unix/X$d" ] && [ "$(tr -dc 0-9 <"/tmp/.X$d-lock" 2>/dev/null)" = "$xpid" ]; then disp=$d; break 2; fi
    sleep 0.1
  done
  kill -KILL -- "-$xpid" 2>/dev/null || true
  wait "$xpid" 2>/dev/null || true
  xpid=""
done
[ -n "$disp" ] || { echo "no display in :160-:199 started" >&2; exit 2; }
# The probed port is free only until the server binds it; the server is ready only once its own
# request log records the readiness probe. Otherwise another process holds the port: retry.
for _ in $(seq 5); do
  port=$(node -e 'const s = require("node:net").createServer().listen(0, "127.0.0.1", () => { console.log(s.address().port); s.close(); });')
  ARTIFACT_ROOT="$artifact" SERVER_REQUEST_LOG="$ev/server-requests.jsonl" ARTIFACT_SERVER_PORT=$port \
    ARTIFACT_MANIFEST_SHA256=$manifest_sha setsid node "$browser/server.mjs" >>"$ev/server.log" 2>&1 &
  spid=$!
  for _ in $(seq 100); do
    kill -0 "$spid" 2>/dev/null || break
    if curl -sf -o /dev/null "http://127.0.0.1:$port/blr/index.html" && [ -s "$ev/server-requests.jsonl" ]; then break 2; fi
    sleep 0.1
  done
  kill -KILL -- "-$spid" 2>/dev/null || true
  wait "$spid" 2>/dev/null || true
  spid=""
done
[ -n "$spid" ] || { echo "the artifact server did not start" >&2; exit 2; }
echo "evidence=$ev display=:$disp port=$port"
{
  echo "chrome=$("$chrome_bin" --version)"
  echo "gpu=$(nvidia-smi --query-gpu=name,driver_version --format=csv,noheader)"
  echo "display=:$disp"
  echo "artifact=$artifact"
  echo "manifest_sha256=$manifest_sha"
  echo "source_commit=$(git -C "$here" rev-parse HEAD 2>/dev/null || echo unknown)"
  echo "harness_changes=$(git -C "$here" status --porcelain -- "$browser" 2>/dev/null | wc -l)"
} >"$ev/environment.txt"
set +e
DISPLAY=":$disp" VK_DRIVER_FILES=${VK_DRIVER_FILES:-/usr/share/vulkan/icd.d/nvidia_icd.json} \
  node "$here/acceptance.mjs" --base "http://127.0.0.1:$port/blr/" --evidence "$ev" --profile "$scratch/profile" \
  --node-modules "$modules" "${extra[@]}" 2>&1 | tee "$ev/acceptance.log"
rc=${PIPESTATUS[0]}
set -e
echo "acceptance_exit=$rc" | tee "$ev/acceptance-exit.txt"
exit "$rc"
