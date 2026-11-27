#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/blr-source-receipt.XXXXXX")"
trap 'rm -rf -- "$fixture"' EXIT

fake_bin="$fixture/fake-bin"
mkdir -p "$fake_bin"
cat > "$fake_bin/python3" <<'EOF'
#!/usr/bin/env bash
printf 'python3 invoked\n' >> "$BLR_RECEIPT_FIXTURE_MARKER"
exit 71
EOF
chmod +x "$fake_bin/python3"
export BLR_RECEIPT_FIXTURE_MARKER="$fixture/side-effect-marker"

source_dir="$fixture/source"
cache_root="$fixture/cache"
run_reject() {
  local label="$1" receipt="$2" source_arg="${3:-$source_dir}" cache_arg="${4:-$cache_root}" output status
  rm -f -- "$BLR_RECEIPT_FIXTURE_MARKER"
  if output="$(PATH="$fake_bin:$PATH" bash "$SCRIPT_DIR/acquire-blender-source.sh" \
    --source-dir "$source_arg" --cache-root "$cache_arg" --receipt "$receipt" 2>&1)"; then
    printf 'accepted invalid receipt (%s): %s\n' "$label" "$receipt" >&2
    exit 1
  else
    status=$?
  fi
  [[ "$status" -eq 2 ]] || {
    printf 'wrong status for %s: %s\n%s\n' "$label" "$status" "$output" >&2
    exit 1
  }
  [[ ! -e "$BLR_RECEIPT_FIXTURE_MARKER" ]] || {
    printf 'acquisition command ran before rejecting %s\n' "$label" >&2
    exit 1
  }
  [[ ! -e "$source_arg" && ! -e "$cache_arg" ]] || {
    printf 'source/cache output created before rejecting %s\n' "$label" >&2
    exit 1
  }
  printf 'INVALID_RECEIPT_REJECTED case=%s status=%s\n' "$label" "$status"
}

run_reject checkout-child "$REPO_ROOT/web/runtime/receipt.json"
run_reject source-child "$source_dir/receipt.json"
run_reject source-root-collision "$source_dir"
run_reject cache-root-collision "$cache_root" "$fixture/cache-collision-source" "$cache_root"
run_reject cache-parent-collision "$fixture/cache-parent" \
  "$fixture/cache-parent-source" "$fixture/cache-parent/cache"
run_reject source-parent-collision "$fixture/source-parent" \
  "$fixture/source-parent/source" "$fixture/source-parent-cache"
printf 'regular\n' > "$fixture/regular-parent"
run_reject non-directory-parent "$fixture/regular-parent/receipt.json" \
  "$fixture/non-directory-source" "$fixture/non-directory-cache"
[[ -f "$fixture/regular-parent" ]] || { echo 'non-directory parent changed during rejection' >&2; exit 1; }
ln -s -- "$REPO_ROOT" "$fixture/checkout-alias"
run_reject checkout-symlink-alias "$fixture/checkout-alias/web/runtime/receipt.json"
ln -s -- "$source_dir" "$fixture/source-alias"
run_reject source-symlink-alias "$fixture/source-alias/receipt.json"
ln -s -- "$fixture/missing-target" "$fixture/broken-receipt"
run_reject broken-symlink "$fixture/broken-receipt"
printf 'existing\n' > "$fixture/existing-receipt"
run_reject existing-file "$fixture/existing-receipt"
run_reject relative-path relative-receipt.json

rm -f -- "$BLR_RECEIPT_FIXTURE_MARKER"
if output="$(PATH="$fake_bin:$PATH" bash "$SCRIPT_DIR/acquire-blender-source.sh" \
  --source-dir "$source_dir" --cache-root "$cache_root" \
  --receipt "$cache_root/blender-source-receipt.json" 2>&1)"; then
  echo 'fake acquisition unexpectedly completed' >&2
  exit 1
else
  status=$?
fi
[[ "$status" -eq 71 && -e "$BLR_RECEIPT_FIXTURE_MARKER" ]] || {
  printf 'valid external cache receipt did not pass validation: status=%s\n%s\n' "$status" "$output" >&2
  exit 1
}
[[ ! -e "$source_dir" && ! -e "$cache_root" ]] || {
  echo 'valid-path probe unexpectedly created source/cache output' >&2
  exit 1
}
echo 'VALID_EXTERNAL_CACHE_RECEIPT_ACCEPTED'
