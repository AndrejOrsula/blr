#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/path_guard.sh"
source_dir="${1:?usage: verify-patched-source.sh SOURCE_DIR}"
pins="$SCRIPT_DIR/pins.json"
patch_file="$SCRIPT_DIR/$(python3 -c 'import json,re,sys; p=json.load(open(sys.argv[1]))["blender"]["patch"]["path"]; assert re.fullmatch(r"patches/[A-Za-z0-9._-]+[.]patch", p), p; print(p)' "$pins")"
expected_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$pins")"
expected_patch_sha="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["patch"]["sha256"])' "$pins")"
expected_diff_sha="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["patch"]["tracked_diff_sha256"])' "$pins")"
[[ "$(git -C "$source_dir" rev-parse HEAD)" = "$expected_revision" ]] || { echo 'source revision mismatch' >&2; exit 1; }
printf '%s  %s\n' "$expected_patch_sha" "$patch_file" | sha256sum -c -
git -C "$source_dir" apply --check --reverse "$patch_file"
git -C "$source_dir" diff --check
actual_diff_sha="$(git -C "$source_dir" diff --binary --full-index HEAD | sha256sum | cut -d ' ' -f1)"
[[ "$actual_diff_sha" = "$expected_diff_sha" ]] || { echo "tracked source diff mismatch: $actual_diff_sha" >&2; exit 1; }
python3 - "$source_dir" "$patch_file" <<'PY'
import pathlib
import subprocess
import sys

source, patch = sys.argv[1:]
expected = set()
for line in subprocess.check_output(["git", "apply", "--numstat", patch], text=True).splitlines():
    fields = line.split("\t")
    expected.add(fields[2])
actual = set()
for line in subprocess.check_output(["git", "-C", source, "status", "--porcelain=v1", "--untracked-files=all"], text=True).splitlines():
    item = line[3:]
    if " -> " in item:
        item = item.split(" -> ", 1)[1]
    actual.add(item)
if actual != expected:
    raise SystemExit(f"source paths differ from pinned patch; unexpected={sorted(actual-expected)}, missing={sorted(expected-actual)}")
print(f"PATCHED_SOURCE_OK tracked_diff_sha256=verified paths={len(actual)}")
PY
python3 - "$source_dir" "$expected_revision" <<'PY'
import hashlib
import pathlib
import subprocess
import sys

source, revision = sys.argv[1:]
pointer = subprocess.check_output(
    ["git", "-C", source, "show", f"{revision}:release/datafiles/startup.blend"], text=True
)
fields = dict(line.split(" ", 1) for line in pointer.splitlines() if " " in line)
expected = fields.get("oid", "").removeprefix("sha256:")
expected_size = int(fields.get("size", "0"))
payload = pathlib.Path(source, "release/datafiles/startup.blend").read_bytes()
actual = hashlib.sha256(payload).hexdigest()
if actual != expected or len(payload) != expected_size:
    raise SystemExit("required startup.blend LFS payload does not match its pinned pointer")
print(f"BLENDER_LFS_OK path=release/datafiles/startup.blend size={len(payload)} sha256={actual}")
PY
