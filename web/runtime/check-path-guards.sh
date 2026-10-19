#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
source "$SCRIPT_DIR/path_guard.sh"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/blr-runtime-path-guards.XXXXXX")"
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp/link-parent"
ln -s "$REPO_ROOT" "$tmp/link-parent/checkout"

resolved="$(blr_runtime_require_outside_checkout "$tmp/external/new-output" output "$REPO_ROOT")"
[[ "$resolved" = "$tmp/external/new-output" ]] || { echo 'valid external path was changed unexpectedly' >&2; exit 1; }
for candidate in "$REPO_ROOT/out" "$REPO_ROOT/../$(basename -- "$REPO_ROOT")/out" "$tmp/link-parent/checkout/out"; do
  if blr_runtime_require_outside_checkout "$candidate" output "$REPO_ROOT" >/dev/null 2>&1; then
    echo "checkout path unexpectedly accepted: $candidate" >&2
    exit 1
  fi
done
echo 'PATH_GUARDS_OK direct=reject traversal=reject symlink=reject external=accept'
