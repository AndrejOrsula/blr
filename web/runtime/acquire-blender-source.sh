#!/usr/bin/env bash
set -euo pipefail
# A caller inside git (a hook, `git rebase -x`) may export an absolute GIT_DIR and GIT_INDEX_FILE;
# the repositories below must never resolve to the caller's repository.
while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
PIN_FILE="$SCRIPT_DIR/pins.json"
source "$SCRIPT_DIR/path_guard.sh"
REPOSITORY="https://projects.blender.org/blender/blender.git"
SOURCE_DIR=""
CACHE_ROOT=""
RECEIPT=""

usage() {
  cat <<'EOF'
Usage: acquire-blender-source.sh --source-dir ABSENT_PATH --cache-root ABSOLUTE_PATH [options]

Options:
  --repository URL_OR_LOCAL_GIT_REPOSITORY  Source mirror; pinned commit is still required
  --receipt PATH                            Write acquisition receipt outside the source tree
EOF
}

while (($#)); do
  case "$1" in
    --source-dir) SOURCE_DIR="${2:?missing value}"; shift 2 ;;
    --cache-root) CACHE_ROOT="${2:?missing value}"; shift 2 ;;
    --repository) REPOSITORY="${2:?missing value}"; shift 2 ;;
    --receipt) RECEIPT="${2:?missing value}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

[[ -n "$SOURCE_DIR" && -n "$CACHE_ROOT" ]] || { usage >&2; exit 2; }
SOURCE_DIR_INPUT="$SOURCE_DIR"
SOURCE_DIR="$(blr_runtime_require_outside_checkout "$SOURCE_DIR" source-dir "$REPO_ROOT")"
CACHE_ROOT="$(blr_runtime_require_outside_checkout "$CACHE_ROOT" cache-root "$REPO_ROOT")"
[[ ! -e "$SOURCE_DIR_INPUT" && ! -L "$SOURCE_DIR_INPUT" ]] || { echo "source-dir already exists: $SOURCE_DIR_INPUT" >&2; exit 2; }
[[ "$SOURCE_DIR" != "$CACHE_ROOT" && "$SOURCE_DIR/" != "$CACHE_ROOT/"* && "$CACHE_ROOT/" != "$SOURCE_DIR/"* ]] || { echo 'source-dir and cache-root must be separate roots' >&2; exit 2; }

if [[ -n "$RECEIPT" ]]; then
  [[ "$RECEIPT" = /* ]] || { echo 'receipt path must be absolute' >&2; exit 2; }
  [[ ! -e "$RECEIPT" && ! -L "$RECEIPT" ]] || { echo "receipt already exists: $RECEIPT" >&2; exit 2; }
  RECEIPT="$(blr_runtime_require_outside_checkout "$RECEIPT" receipt "$REPO_ROOT")"
  RECEIPT="$(blr_runtime_require_not_within "$RECEIPT" receipt "$SOURCE_DIR")"
  [[ ! -e "$RECEIPT" && ! -L "$RECEIPT" ]] || { echo "receipt already exists: $RECEIPT" >&2; exit 2; }
  for root in "$SOURCE_DIR" "$CACHE_ROOT"; do
    [[ "$RECEIPT" != "$root" && "$root/" != "$RECEIPT/"* ]] || {
      echo "receipt path must not equal or contain source-dir/cache-root: $RECEIPT" >&2
      exit 2
    }
  done
  receipt_parent="$(dirname -- "$RECEIPT")"
  while [[ ! -e "$receipt_parent" && ! -L "$receipt_parent" ]]; do
    next_parent="$(dirname -- "$receipt_parent")"
    [[ "$next_parent" != "$receipt_parent" ]] || break
    receipt_parent="$next_parent"
  done
  [[ -d "$receipt_parent" ]] || {
    echo "receipt parent component is not a directory: $receipt_parent" >&2
    exit 2
  }
fi

PATCH_FILE="$SCRIPT_DIR/$(python3 -c 'import json,re,sys; p=json.load(open(sys.argv[1]))["blender"]["patch"]["path"]; assert re.fullmatch(r"patches/[A-Za-z0-9._-]+[.]patch", p), p; print(p)' "$PIN_FILE")"
PIN="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$PIN_FILE")"
EXPECTED_PATCH_SHA="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["patch"]["sha256"])' "$PIN_FILE")"
ACTUAL_PATCH_SHA="$(sha256sum "$PATCH_FILE" | cut -d ' ' -f 1)"
[[ "$ACTUAL_PATCH_SHA" = "$EXPECTED_PATCH_SHA" ]] || { echo 'Blender patch checksum mismatch' >&2; exit 1; }

mkdir -p "$CACHE_ROOT"
if [[ ! -e "$CACHE_ROOT/.blr-runtime-cache-v1" ]]; then
  if [[ -n "$(find "$CACHE_ROOT" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null)" ]]; then
    echo 'cache-root is nonempty and lacks .blr-runtime-cache-v1 ownership marker' >&2
    exit 2
  fi
  : > "$CACHE_ROOT/.blr-runtime-cache-v1"
fi
git init -q "$SOURCE_DIR"
git -C "$SOURCE_DIR" remote add origin "$REPOSITORY"
if [[ -d "$REPOSITORY" ]] && git -C "$REPOSITORY" rev-parse --git-dir >/dev/null 2>&1; then
  source_objects="$(git -C "$REPOSITORY" rev-parse --path-format=absolute --git-path objects)"
  alternates="$(git -C "$SOURCE_DIR" rev-parse --path-format=absolute --git-path objects/info/alternates)"
  mkdir -p "$(dirname "$alternates")"
  printf '%s\n' "$source_objects" > "$alternates"
  git -C "$SOURCE_DIR" cat-file -e "$PIN^{commit}" || { echo "local source lacks pinned commit $PIN" >&2; exit 1; }
else
  git -C "$SOURCE_DIR" fetch --depth=1 origin "$PIN"
fi
git -C "$SOURCE_DIR" update-ref refs/remotes/origin/pinned "$PIN"
GIT_LFS_SKIP_SMUDGE=1 git -C "$SOURCE_DIR" checkout --detach "$PIN"
ACTUAL_REVISION="$(git -C "$SOURCE_DIR" rev-parse HEAD)"
[[ "$ACTUAL_REVISION" = "$PIN" ]] || { echo "wrong Blender revision: $ACTUAL_REVISION" >&2; exit 1; }
git -C "$SOURCE_DIR" apply --check "$PATCH_FILE"
git -C "$SOURCE_DIR" apply "$PATCH_FILE"

# Blender's top-level CMake configure validates the startup blend, and the runtime asset lock
# selects the colour-management ICC profiles, which are also Git LFS objects. Keep exactly these
# payloads in the explicit private cache rather than relying on a machine-wide Git LFS store or
# downloading unrelated test assets.
LFS_PATHS=(release/datafiles/startup.blend release/datafiles/colormanagement/)
git -C "$SOURCE_DIR" config lfs.storage "$CACHE_ROOT/git-lfs"
git -C "$SOURCE_DIR" lfs pull --include='release/datafiles/startup.blend,release/datafiles/colormanagement/**' --exclude=
lfs_payloads="$(python3 - "$SOURCE_DIR" "$PIN" "${LFS_PATHS[@]}" <<'PY'
import hashlib
import json
import pathlib
import subprocess
import sys

source, revision, *selection = sys.argv[1:]
tracked = subprocess.check_output(
    ["git", "-C", source, "ls-tree", "-r", "--name-only", revision, "--", *selection], text=True
).splitlines()
payloads = {}
for path in tracked:
    blob = subprocess.check_output(["git", "-C", source, "cat-file", "blob", f"{revision}:{path}"])
    if not blob.startswith(b"version https://git-lfs.github.com/spec/v1\n"):
        continue
    fields = dict(line.split(" ", 1) for line in blob.decode("ascii").splitlines() if " " in line)
    expected = fields.get("oid", "").removeprefix("sha256:")
    expected_size = int(fields.get("size", "0"))
    payload = pathlib.Path(source, path).read_bytes()
    actual = hashlib.sha256(payload).hexdigest()
    if actual != expected or len(payload) != expected_size:
        raise SystemExit(f"required LFS payload does not match its pinned pointer: {path}")
    payloads[path] = {"size": len(payload), "sha256": actual}
    print(f"BLENDER_LFS_OK path={path} size={len(payload)} sha256={actual}", file=sys.stderr)
if "release/datafiles/startup.blend" not in payloads:
    raise SystemExit("required startup.blend LFS payload is missing")
print(json.dumps(payloads, sort_keys=True))
PY
)"
"$SCRIPT_DIR/verify-patched-source.sh" "$SOURCE_DIR"

if [[ -n "$RECEIPT" ]]; then
  mkdir -p "$(dirname "$RECEIPT")"
  python3 - "$RECEIPT" "$SOURCE_DIR" "$ACTUAL_REVISION" "$ACTUAL_PATCH_SHA" "$lfs_payloads" <<'PY'
import json
import subprocess
import sys

path, source, revision, patch_sha, lfs_payloads = sys.argv[1:]
status = subprocess.check_output(["git", "-C", source, "status", "--short"], text=True)
payload = {
    "schema": "blr-runtime-source-receipt-v1",
    "blender_revision": revision,
    "patch_sha256": patch_sha,
    "lfs_payloads": json.loads(lfs_payloads),
    "source_status_short": status.splitlines(),
}
with open(path, "x", encoding="utf-8") as f:
    json.dump(payload, f, indent=2)
    f.write("\n")
PY
fi

printf 'BLENDER_SOURCE_OK revision=%s patch_sha256=%s\n' "$ACTUAL_REVISION" "$ACTUAL_PATCH_SHA"
