#!/usr/bin/env bash
set -euo pipefail
umask 077
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
base_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$SCRIPT_DIR/../pins.json")"

source_dir="" lfs_cache=""
while (($#)); do
  case "$1" in
    --source-dir) source_dir="${2:?}"; shift 2 ;;
    --lfs-cache) lfs_cache="${2:?}"; shift 2 ;;
    -h|--help)
      printf '%s\n' 'Usage: fetch-gui-lfs-assets.sh --source-dir PINNED_BLENDER_GIT --lfs-cache ABSENT_EXTERNAL_CACHE'
      exit 0
      ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
[[ "$source_dir" = /* && "$lfs_cache" = /* ]] || { echo 'source-dir and lfs-cache must be absolute' >&2; exit 2; }
source_dir="$(realpath -e -- "$source_dir")"
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
case "$source_dir/" in "$repo_root/"*) echo 'Blender source must stay outside the repository checkout' >&2; exit 2 ;; esac
[[ "$lfs_cache" = /* ]] || { echo 'lfs-cache must be an absolute path' >&2; exit 2; }
lfs_cache="$(realpath -m -- "$lfs_cache")"
case "$lfs_cache/" in "$repo_root/"*) echo 'LFS cache must stay outside the repository checkout' >&2; exit 2 ;; esac
case "$source_dir/" in "$lfs_cache/"*) echo 'LFS cache must be separate from Blender source' >&2; exit 2 ;; esac
case "$lfs_cache/" in "$source_dir/"*) echo 'LFS cache must be separate from Blender source' >&2; exit 2 ;; esac
[[ ! -e "$lfs_cache" ]] || { echo 'lfs-cache must be absent; refusing to reuse or overwrite cache' >&2; exit 2; }
log_path="$(dirname "$lfs_cache")/fetch-gui-lfs-assets-$(basename "$lfs_cache").log"
receipt_path="$(dirname "$lfs_cache")/gui-lfs-fetch-receipt-$(basename "$lfs_cache").json"
[[ ! -e "$log_path" && ! -L "$log_path" ]] || { echo "fetch log already exists: $log_path" >&2; exit 2; }
[[ ! -e "$receipt_path" && ! -L "$receipt_path" ]] || { echo "fetch receipt already exists: $receipt_path" >&2; exit 2; }
[[ "$(git -C "$source_dir" rev-parse HEAD)" = "$base_revision" ]] || { echo 'input source is not the pinned Blender base revision' >&2; exit 1; }

python3 - "$source_dir" "$lfs_cache" "$base_revision" <<'PY'
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

source, cache = map(Path, sys.argv[1:3])
revision = sys.argv[3]
log = cache.parent / f"fetch-gui-lfs-assets-{cache.name}.log"
receipt = cache.parent / f"gui-lfs-fetch-receipt-{cache.name}.json"
if cache.exists() or cache.is_symlink() or log.exists() or log.is_symlink() or receipt.exists() or receipt.is_symlink():
    raise SystemExit("cache, fetch log, and receipt outputs must all be absent before fetching")
paths = subprocess.check_output(
    ["git", "-C", str(source), "ls-tree", "-r", "--name-only", "HEAD"], text=True
).splitlines()
prefixes = (
    "release/datafiles/startup.blend", "release/datafiles/fonts/",
    "release/datafiles/icons/", "release/datafiles/icons_blend/",
    "release/datafiles/icons_svg/", "release/datafiles/cursors/",
    "release/datafiles/splash.png", "release/datafiles/studiolights/",
    "release/datafiles/userdef/", "scripts/startup/bl_app_templates_system/",
    "scripts/templates_py/", "scripts/templates_toml/",
)
selected = [p for p in paths if any(p == root or p.startswith(root) for root in prefixes)]
objects = {}
for path in selected:
    blob = subprocess.check_output(["git", "-C", str(source), "cat-file", "blob", f"HEAD:{path}"])
    if not blob.startswith(b"version https://git-lfs.github.com/spec/v1\n"):
        continue
    fields = dict(line.split(" ", 1) for line in blob.decode("ascii").splitlines() if " " in line)
    oid = fields.get("oid", "")
    size = fields.get("size", "")
    if not oid.startswith("sha256:") or len(oid) != 71 or not oid[7:].isalnum() or not size.isdigit():
        raise SystemExit(f"malformed Git LFS pointer: {path}")
    oid = oid[7:]
    row = objects.setdefault(oid, {"oid": oid, "size": int(size), "paths": []})
    if row["size"] != int(size):
        raise SystemExit(f"inconsistent Git LFS sizes for {oid}")
    row["paths"].append(path)

if not objects:
    raise SystemExit("selected GUI assets contain no Git LFS pointers; refusing empty cache")
workdir = None
cache_published = False
log_published = False
receipt_created = False
try:
    workdir = Path(tempfile.mkdtemp(prefix=f".{cache.name}.fetch-", dir=cache.parent))
    work_cache = workdir / "cache"
    work_log = workdir / "fetch.log"
    work_receipt = workdir / "fetch-receipt.json"
    work_cache.mkdir(mode=0o700)
    include = ",".join(selected)
    command = [
        "git", "-C", str(source), "-c", f"lfs.storage={work_cache}", "lfs", "fetch",
        "origin", "HEAD", "--include", include, "--exclude", "",
    ]
    with work_log.open("x", encoding="utf-8") as stream:
        result = subprocess.run(command, stdout=stream, stderr=subprocess.STDOUT)
    if result.returncode:
        raise SystemExit(f"git lfs fetch failed ({result.returncode}); temporary cache and log were removed")

    for oid, row in objects.items():
        obj = work_cache / "objects" / oid[:2] / oid[2:4] / oid
        if not obj.is_file() or obj.is_symlink():
            raise SystemExit(f"fetched LFS object missing from isolated cache: {oid}")
        digest = hashlib.sha256(obj.read_bytes()).hexdigest()
        if digest != oid or obj.stat().st_size != row["size"]:
            raise SystemExit(f"fetched LFS object failed OID/size verification: {oid}")

    payload = {
        "schema": "blr-blender-gui-lfs-fetch-v1",
        "blender_revision": revision,
        "endpoint": "https://projects.blender.org/blender/blender.git/info/lfs",
        "cache": str(cache),
        "objects": sorted(objects.values(), key=lambda row: row["oid"]),
        "fetch_log_sha256": hashlib.sha256(work_log.read_bytes()).hexdigest(),
    }
    with work_receipt.open("x", encoding="utf-8") as stream:
        json.dump(payload, stream, indent=2, sort_keys=True)
        stream.write("\n")
    work_cache.rename(cache)
    cache_published = True
    work_log.rename(log)
    log_published = True
    work_receipt.rename(receipt)
    receipt_created = True
except BaseException:
    if receipt_created and receipt.exists():
        receipt.unlink()
    if log_published and log.exists():
        log.unlink()
    if cache_published and cache.exists():
        shutil.rmtree(cache)
    if workdir is not None and workdir.exists():
        shutil.rmtree(workdir)
    raise
if workdir is not None:
    workdir.rmdir()
print(f"BLENDER_GUI_LFS_FETCH_OK objects={len(objects)} files={sum(len(row['paths']) for row in objects.values())} receipt={receipt}")
PY
