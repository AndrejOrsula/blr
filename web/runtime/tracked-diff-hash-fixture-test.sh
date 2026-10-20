#!/usr/bin/env bash
set -euo pipefail
# A commit hook in a linked worktree exports an absolute GIT_DIR and GIT_INDEX_FILE; the
# fixture repositories below must never resolve to the caller's repository.
while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)
# The fixture repository and the verifier's diff must not depend on caller signing, hook,
# init-template or diff settings.
export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_NOSYSTEM=1

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/blr-tracked-diff-hash.XXXXXX")"
trap 'rm -rf -- "$fixture"' EXIT

tools="$fixture/tools"
source="$fixture/source"
mkdir -p "$tools/patches" "$source/release/datafiles"
cp -- "$SCRIPT_DIR/verify-patched-source.sh" "$tools/verify-patched-source.sh"
cp -- "$SCRIPT_DIR/path_guard.sh" "$tools/path_guard.sh"

git -C "$source" init -q
git -C "$source" config user.name fixture
git -C "$source" config user.email fixture@example.invalid
printf 'baseline\n%.0s' {1..32} > "$source/tracked.txt"
payload='tiny hydrated startup bytes\n'
payload_sha="$(printf '%b' "$payload" | sha256sum | cut -d ' ' -f1)"
payload_size="$(printf '%b' "$payload" | wc -c | tr -d ' ')"
printf 'version https://git-lfs.github.com/spec/v1\noid sha256:%s\nsize %s\n' \
  "$payload_sha" "$payload_size" > "$source/release/datafiles/startup.blend"
git -C "$source" add tracked.txt release/datafiles/startup.blend
git -C "$source" commit -qm baseline
revision="$(git -C "$source" rev-parse HEAD)"

printf 'changed\n%.0s' {1..32} > "$source/tracked.txt"
printf '%b' "$payload" > "$source/release/datafiles/startup.blend"
git -C "$source" -c core.abbrev=12 diff --binary --full-index HEAD > "$tools/patches/blender-fixture-headless.patch"
patch_sha="$(sha256sum "$tools/patches/blender-fixture-headless.patch" | cut -d ' ' -f1)"
diff_sha="$(git -C "$source" -c core.abbrev=12 diff --binary --full-index HEAD | sha256sum | cut -d ' ' -f1)"
python3 - "$tools/pins.json" "$revision" "$patch_sha" "$diff_sha" <<'PY'
import json
import pathlib
import sys

path, revision, patch_sha, diff_sha = sys.argv[1:]
pathlib.Path(path).write_text(json.dumps({
    "blender": {
        "revision": revision,
        "patch": {
            "path": "patches/blender-fixture-headless.patch",
            "sha256": patch_sha,
            "tracked_diff_sha256": diff_sha,
        },
    },
}, indent=2) + "\n")
PY

for abbrev in 4 12; do
  output="$(cd "$source" && GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.abbrev GIT_CONFIG_VALUE_0="$abbrev" \
    bash "$tools/verify-patched-source.sh" "$source")"
  [[ "$output" == *'PATCHED_SOURCE_OK tracked_diff_sha256=verified paths=2'* ]] || {
    printf 'verifier omitted success marker for core.abbrev=%s\n%s\n' "$abbrev" "$output" >&2
    exit 1
  }
  [[ "$output" == *'BLENDER_LFS_OK path=release/datafiles/startup.blend'* ]] || {
    printf 'verifier omitted LFS marker for core.abbrev=%s\n%s\n' "$abbrev" "$output" >&2
    exit 1
  }
  printf 'FULL_INDEX_VERIFIER_OK core.abbrev=%s\n' "$abbrev"
done

sed 's/diff --binary --full-index HEAD/diff --binary HEAD/' \
  "$SCRIPT_DIR/verify-patched-source.sh" > "$tools/verify-patched-source-legacy.sh"
if output="$(cd "$source" && GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.abbrev GIT_CONFIG_VALUE_0=4 \
  bash "$tools/verify-patched-source-legacy.sh" "$source" 2>&1)"; then
  echo 'legacy abbreviated verifier unexpectedly accepted the canonical full-index digest' >&2
  exit 1
fi
[[ "$output" == *'tracked source diff mismatch:'* ]] || {
  printf 'legacy verifier failed for an unexpected reason:\n%s\n' "$output" >&2
  exit 1
}
echo 'LEGACY_ABBREVIATED_VERIFIER_REJECTED'
