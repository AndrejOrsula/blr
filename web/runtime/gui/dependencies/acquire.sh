#!/usr/bin/env bash
set -euo pipefail
umask 077
# A caller inside git (a hook, `git rebase -x`) may export an absolute GIT_DIR and GIT_INDEX_FILE;
# the repositories below must never resolve to the caller's repository.
while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)

usage() { printf 'Usage: %s --dependencies-root ABSOLUTE_NEW_DIR [--checkout ABSOLUTE_REPO]\n' "$0" >&2; }
ROOT=""
CHECKOUT="$(cd "$(dirname "$0")/../../../.." && pwd -P)"
while (($#)); do
  case "$1" in
    --dependencies-root) (($# >= 2)) || { usage; exit 2; }; ROOT="$2"; shift 2 ;;
    --checkout) (($# >= 2)) || { usage; exit 2; }; CHECKOUT="$2"; shift 2 ;;
    *) usage; exit 2 ;;
  esac
done
[[ "$ROOT" = /* && "$CHECKOUT" = /* ]] || { usage; exit 2; }
[[ "$ROOT" != *';'* && "$ROOT" != *$'\n'* ]] || { printf 'dependencies-root cannot contain semicolons or newlines\n' >&2; exit 2; }
HERE="$(cd "$(dirname "$0")" && pwd -P)"
source "$HERE/../../path_guard.sh"
ROOT="$(blr_runtime_require_outside_checkout "$ROOT" dependencies-root "$CHECKOUT")"
[[ ! -e "$ROOT" && ! -L "$ROOT" ]] || { printf 'dependencies-root already exists: %s\n' "$ROOT" >&2; exit 2; }

PINS="$HERE/pins.json"
pin() { python3 -c 'import json,sys; v=json.load(open(sys.argv[1])); print(v[sys.argv[2]][sys.argv[3]])' "$PINS" "$1" "$2"; }
mkdir -m 700 -- "$ROOT"
printf '%s\n' blr-gui-shader-dependencies-v1 > "$ROOT/.blr-shader-dependencies-owned-v1"
mkdir -m 700 -- "$ROOT/shaderc-unified" "$ROOT/tint"
mkdir -m 700 -- "$ROOT/shaderc-unified/source" "$ROOT/tint/deps"
mkdir -m 700 -- "$ROOT/tint/deps/src"

clone_at() {
  local url="$1" revision="$2" destination="$3"
  mkdir -m 700 -- "$destination"
  git -C "$destination" init -q
  git -C "$destination" remote add origin "$url"
  git -C "$destination" fetch --depth 1 origin "$revision"
  git -C "$destination" checkout --detach -q FETCH_HEAD
  [[ "$(git -C "$destination" rev-parse HEAD)" = "$revision" ]] || {
    printf 'checkout did not resolve to requested commit: %s\n' "$destination" >&2; return 1;
  }
}

clone_at "$(pin shaderc repository)" "$(pin shaderc revision)" "$ROOT/shaderc-unified/source/shaderc"
clone_at "$(pin glslang repository)" "$(pin glslang revision)" "$ROOT/shaderc-unified/source/glslang"
clone_at "$(pin dawn_tint repository)" "$(pin dawn_tint revision)" "$ROOT/tint/deps/src/dawn"

python3 "$HERE/patch_sources.py" --root "$ROOT" --recipe "$HERE"

(cd "$ROOT/tint/deps/src/dawn" && python3 tools/fetch_dawn_dependencies.py)
while IFS=: read -r relative revision; do
  [[ "$(git -C "$ROOT/$relative" rev-parse HEAD)" = "$revision" ]] || {
    printf 'Dawn dependency pin mismatch: %s\n' "$relative" >&2; exit 1;
  }
done <<EOF
tint/deps/src/dawn/third_party/abseil-cpp:$(pin abseil_cpp revision)
tint/deps/src/dawn/third_party/spirv-headers/src:$(pin spirv_headers revision)
tint/deps/src/dawn/third_party/spirv-tools/src:$(pin spirv_tools revision)
EOF

git -C "$ROOT/tint/deps/src/dawn" diff --check
git -C "$ROOT/shaderc-unified/source/shaderc" diff --check
python3 "$HERE/write_acquisition_receipt.py" --root "$ROOT" --recipe "$HERE"
printf 'GUI_SHADER_SOURCES_ACQUIRED root=%s\n' "$ROOT"
