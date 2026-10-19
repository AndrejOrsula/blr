#!/usr/bin/env bash
set -euo pipefail
# A caller inside git (a hook, `git rebase -x`) may export an absolute GIT_DIR and GIT_INDEX_FILE;
# the repositories below must never resolve to the caller's repository.
while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)
umask 077
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
source "$SCRIPT_DIR/../path_guard.sh"
base_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$SCRIPT_DIR/../pins.json")"

source_dir="" cache_root="" repository="https://projects.blender.org/blender/blender.git"
patch_file="" source_receipt="" source_freeze_receipt="" receipt=""
while (($#)); do
  case "$1" in
    --source-dir) source_dir="${2:?}"; shift 2 ;;
    --cache-root) cache_root="${2:?}"; shift 2 ;;
    --repository) repository="${2:?}"; shift 2 ;;
    --patch) patch_file="${2:?}"; shift 2 ;;
    --source-draft-receipt) source_receipt="${2:?}"; shift 2 ;;
    --source-freeze-receipt) source_freeze_receipt="${2:?}"; shift 2 ;;
    --receipt) receipt="${2:?}"; shift 2 ;;
    -h|--help) printf '%s\n' 'Usage: acquire-gui-source.sh --source-dir ABSENT_DIR --cache-root DIR --patch FILE --source-draft-receipt FILE --source-freeze-receipt FILE [--repository URL] [--receipt ABSENT_FILE]'; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
for name in source_dir cache_root patch_file source_receipt source_freeze_receipt; do
  [[ -n "${!name}" ]] || { printf 'missing required input: %s\n' "$name" >&2; exit 2; }
done
source_dir="$(blr_runtime_require_outside_checkout "$source_dir" source-dir "$REPO_ROOT")"
cache_root="$(blr_runtime_require_outside_checkout "$cache_root" cache-root "$REPO_ROOT")"
[[ ! -e "$source_dir" ]] || { echo 'source-dir must be absent' >&2; exit 2; }
blr_runtime_require_disjoint "$source_dir" source-dir "$cache_root" cache-root >/dev/null
[[ "$(realpath -e -- "$patch_file")" = "$patch_file" && "$(realpath -e -- "$source_receipt")" = "$source_receipt" && "$(realpath -e -- "$source_freeze_receipt")" = "$source_freeze_receipt" ]] || { echo 'patch, draft receipt, and source-freeze receipt must be existing canonical absolute paths' >&2; exit 2; }
[[ -f "$patch_file" && -f "$source_receipt" && -f "$source_freeze_receipt" ]] || { echo 'draft patch or source receipt is missing' >&2; exit 2; }
if [[ -n "$receipt" ]]; then
  receipt="$(blr_runtime_require_outside_checkout "$receipt" receipt "$REPO_ROOT")"
  [[ ! -e "$receipt" ]] || { echo 'receipt must be absent' >&2; exit 2; }
  blr_runtime_require_disjoint "$receipt" receipt "$source_dir" source-dir >/dev/null
  blr_runtime_require_disjoint "$receipt" receipt "$cache_root" cache-root >/dev/null
fi
python3 "$SCRIPT_DIR/verify-source-freeze.py" --draft-receipt "$source_receipt" --freeze-receipt "$source_freeze_receipt" --patch "$patch_file"
if [[ -e "$cache_root" ]]; then
  [[ -f "$cache_root/.blr-gui-cache-v1" ]] || { echo 'existing cache lacks GUI ownership marker' >&2; exit 2; }
else
  mkdir -p "$cache_root"
  : > "$cache_root/.blr-gui-cache-v1"
fi
git init -q "$source_dir"
git -C "$source_dir" remote add origin "$repository"
git -C "$source_dir" fetch --depth=1 origin "$base_revision"
GIT_LFS_SKIP_SMUDGE=1 git -C "$source_dir" checkout --detach FETCH_HEAD
[[ "$(git -C "$source_dir" rev-parse HEAD)" = "$base_revision" ]] || { echo 'source checkout does not match the pinned Blender base revision' >&2; exit 1; }
git -C "$source_dir" apply --check "$patch_file"
git -C "$source_dir" apply "$patch_file"
if [[ -n "$receipt" ]]; then
  python3 - "$receipt" "$source_dir" "$patch_file" "$source_receipt" "$source_freeze_receipt" <<'PY'
import hashlib, json, pathlib, subprocess, sys
out, source, patch, draft, freeze = map(pathlib.Path, sys.argv[1:])
base = json.loads(draft.read_text())
payload = {"schema":"blr-blender-gui-source-acquisition-v1", "blender_revision":subprocess.check_output(["git","-C",str(source),"rev-parse","HEAD"],text=True).strip(), "draft_patch_sha256":hashlib.sha256(patch.read_bytes()).hexdigest(), "draft_receipt_sha256":hashlib.sha256(draft.read_bytes()).hexdigest(), "source_freeze_receipt_sha256":hashlib.sha256(freeze.read_bytes()).hexdigest(), "source_freeze_receipt_path":str(freeze), "qualification":base["qualification"]}
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps(payload, indent=2, sort_keys=True)+"\n")
PY
fi
printf 'BLENDER_GUI_SOURCE_ACQUIRED revision=%s status=frozen-for-build-verification\n' "$(git -C "$source_dir" rev-parse HEAD)"
