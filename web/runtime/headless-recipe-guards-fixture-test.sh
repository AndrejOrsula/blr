#!/usr/bin/env bash
set -euo pipefail
unset BASH_ENV ENV CDPATH

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/blr-headless-recipe-guards.XXXXXX")"
trap 'rm -rf -- "$tmp"' EXIT

sdk="$tmp/sdk"
sdk_cache="$sdk/upstream/emscripten/cache"
bin="$tmp/bin"
private_em_cache="$tmp/em-cache"
export BLR_FIXTURE_PINS="$SCRIPT_DIR/pins.json"
mkdir -p "$sdk/upstream/emscripten" "$sdk_cache" "$bin" "$private_em_cache"
printf 'fixture-sdk-cache\n' > "$sdk_cache/sentinel"
cat > "$sdk/emsdk_env.sh" <<'SH'
export EM_CACHE="${BLR_FIXTURE_SDK_CACHE:?}"
if [[ -n "${BLR_FIXTURE_ACTIVATED:-}" ]]; then
  touch "$BLR_FIXTURE_ACTIVATED"
fi
export PATH="${BLR_FIXTURE_BIN:?}:$PATH"
SH
cat > "$bin/em-config" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" = CACHE ]] || exit 2
printf '%s\n' "${EM_CACHE:?}"
SH
cat > "$bin/emcc" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" = --version ]] || exit 2
[[ "${EM_CACHE:?}" = "${BLR_FIXTURE_PRIVATE_CACHE:?}" ]] || {
  printf 'emcc saw SDK cache: %s\n' "$EM_CACHE" >&2
  exit 1
}
python3 -c 'import json,sys; print("emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld)", json.load(open(sys.argv[1]))["emscripten"]["emcc_version"])' "$BLR_FIXTURE_PINS"
SH
chmod +x "$bin/em-config" "$bin/emcc"
export BLR_FIXTURE_SDK_CACHE="$sdk_cache"
export BLR_FIXTURE_BIN="$bin"
export BLR_FIXTURE_PRIVATE_CACHE="$private_em_cache"

for entrypoint in \
  "$SCRIPT_DIR/dependencies/scripts/dep_common.sh" \
  "$SCRIPT_DIR/python/build-cpython.sh" \
  "$SCRIPT_DIR/build-bridge-staticlib.sh"; do
  if grep -Eq 'source .*emsdk_env\.sh' "$entrypoint"; then
    printf 'direct SDK activation bypasses the cache verifier: %s\n' "$entrypoint" >&2
    exit 1
  fi
done
printf 'COMPILER_ENTRYPOINTS_USE_CACHE_VERIFIED_ACTIVATION\n'

# The Blender builder must bind its absent output with mkdir, verify inputs
# again after compilation, and keep the build log in the owned cache.
# shellcheck disable=SC2016 # the pattern is the recipe's literal text
if ! grep -Fq '[[ ! -e "$requested_output_dir" && ! -L "$requested_output_dir" ]]' "$SCRIPT_DIR/build-blender.sh"; then
  printf 'Blender output guard does not reject a dangling symlink\n' >&2
  exit 1
fi
# shellcheck disable=SC2016 # the pattern is the recipe's literal text
if ! grep -Fq 'mkdir "$output_dir"' "$SCRIPT_DIR/build-blender.sh"; then
  printf 'Blender output is not claimed with plain mkdir\n' >&2
  exit 1
fi
# shellcheck disable=SC2016 # the pattern is the recipe's literal text
if ! grep -Fq 'cmp -s "$prebuild_receipt" "$postbuild_receipt"' "$SCRIPT_DIR/build-blender.sh"; then
  printf 'Blender builder does not compare pre-build and final dependency receipts\n' >&2
  exit 1
fi
# shellcheck disable=SC2016 # the pattern is the recipe's literal text
if grep -Fq 'log="$(dirname "$output_dir")/build.log"' "$SCRIPT_DIR/build-blender.sh"; then
  printf 'Blender build log is outside the owned output/cache roots\n' >&2
  exit 1
fi
printf 'BLENDER_BUILD_OUTPUT_AND_RECEIPT_GUARDS_PRESENT\n'
# The bundled Node path and expected compression version come from the same
# exact SDK pins that the runtime verifier checks.
if ! grep -Fq 'node_version' "$SCRIPT_DIR/build-blender.sh" || \
  ! grep -Fq 'removeprefix(chr(118))' "$SCRIPT_DIR/build-blender.sh" || \
  grep -Eq 'node/22\.16\.0_64bit|v22\.16\.0' "$SCRIPT_DIR/build-blender.sh"; then
  printf 'Blender builder does not derive Node from the exact SDK pins\n' >&2
  exit 1
fi
printf 'BLENDER_NODE_VERSION_AND_PATH_READ_FROM_PINS\n'
# shellcheck disable=SC2016 # These literals must match the recipe source.
if ! grep -Fq -- '-DCMAKE_CROSSCOMPILING_EMULATOR:FILEPATH="$node"' "$SCRIPT_DIR/configure-blender.sh" || \
  ! grep -Fq -- '-DNODE_JS_EXECUTABLE:FILEPATH="$node"' "$SCRIPT_DIR/configure-blender.sh"; then
  printf 'headless configure does not replace cached Node executables on configure and reconfigure\n' >&2
  exit 1
fi
# shellcheck disable=SC2016 # These literals must match the recipe source.
if ! grep -Fq 'expect_cache_value CMAKE_CROSSCOMPILING_EMULATOR "$node"' "$SCRIPT_DIR/build-blender.sh" || \
  ! grep -Fq 'expect_cache_value NODE_JS_EXECUTABLE "$node"' "$SCRIPT_DIR/build-blender.sh" || \
  ! grep -Fq 'PATH="$(dirname -- "$node"):$PATH" cmake --build' "$SCRIPT_DIR/build-blender.sh"; then
  printf 'headless build does not validate cached Node and pin PATH for generated recipes\n' >&2
  exit 1
fi
printf 'BLENDER_NODE_CACHE_AND_SHEBANG_GUARDS_PRESENT\n'
fake_blender_build="$tmp/fake-blender-build"
dangling_output="$tmp/dangling-blender-output"
mkdir -p "$fake_blender_build"
ln -s "$tmp/not-created-output" "$dangling_output"
if EM_CACHE="$private_em_cache" "$SCRIPT_DIR/build-blender.sh" \
  --build-dir "$fake_blender_build" --output-dir "$dangling_output" --emsdk "$sdk" \
  >"$tmp/dangling-output.log" 2>&1; then
  printf 'Blender builder accepted a dangling output symlink\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/dangling-output.log")" = *'output-dir must not already exist'* ]]
[[ ! -e "$tmp/not-created-output" ]]
printf 'BLENDER_DANGLING_OUTPUT_SYMLINK_REJECTED\n'

# Dependency recipes reject a cache alias before SDK activation or cache writes.
bad_dep_cache="$tmp/dependency-cache"
mkdir -p "$bad_dep_cache/inside"
export BLR_FIXTURE_ACTIVATED="$tmp/bad-dependency-sdk-activated"
if BLR_RUNTIME_CACHE_ROOT="$bad_dep_cache" BLR_RUNTIME_SYSROOT="$bad_dep_cache/sysroot" \
  EMSDK="$sdk" EM_CACHE="$bad_dep_cache/inside" \
  bash -c 'source "$1"' _ "$SCRIPT_DIR/dependencies/scripts/dep_common.sh" \
  >"$tmp/bad-dependency.log" 2>&1; then
  printf 'dependency cache overlap was accepted\n' >&2
  exit 1
fi
[[ ! -e "$BLR_FIXTURE_ACTIVATED" && ! -e "$bad_dep_cache/.blr-runtime-cache-v1" ]]
printf 'DEPENDENCY_EM_CACHE_OVERLAP_REJECTED_BEFORE_MUTATION\n'
unset BLR_FIXTURE_ACTIVATED

bad_build_cache="$tmp/dependencies-cache-overlap"
mkdir -p "$bad_build_cache/inside"
if EM_CACHE="$bad_build_cache/inside" "$SCRIPT_DIR/build-dependencies.sh" \
  --cache-root "$bad_build_cache" --emsdk "$sdk" \
  --sysroot "$bad_build_cache/wasm-sysroot" --jobs 1 >"$tmp/build-dependencies-overlap.log" 2>&1; then
  printf 'build-dependencies EM_CACHE overlap was accepted\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/build-dependencies-overlap.log")" = *'em-cache overlaps cache-root'* ]]
[[ ! -e "$bad_build_cache/.blr-runtime-cache-v1" && ! -e "$bad_build_cache/wasm-sysroot" ]]
printf 'BUILD_DEPENDENCIES_EM_CACHE_OVERLAP_REJECTED_BEFORE_MUTATION\n'
source_alias_cache="$tmp/dependencies-source-alias"
mkdir -p "$source_alias_cache"
if EM_CACHE="$private_em_cache" "$SCRIPT_DIR/build-dependencies.sh" \
  --cache-root "$source_alias_cache" --emsdk "$sdk" \
  --sysroot "$source_alias_cache/dependencies/sysroot" --jobs 1 \
  >"$tmp/build-dependencies-source-alias.log" 2>&1; then
  printf 'build-dependencies sysroot overlap with dependency sources was accepted\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/build-dependencies-source-alias.log")" = *'sysroot overlaps dependency-sources-and-builds'* ]]
[[ ! -e "$source_alias_cache/.blr-runtime-cache-v1" ]]
printf 'BUILD_DEPENDENCIES_SYSROOT_SOURCE_OVERLAP_REJECTED_BEFORE_MUTATION\n'

# A fake SDK deliberately overwrites EM_CACHE. dep_common must restore the
# caller's isolated cache before its compiler version probe and directory setup.
dep_cache="$tmp/dependency-cache-valid"
mkdir -p "$dep_cache"
BLR_RUNTIME_CACHE_ROOT="$dep_cache" BLR_RUNTIME_SYSROOT="$dep_cache/wasm-sysroot" \
  EMSDK="$sdk" EM_CACHE="$private_em_cache" \
  bash -c 'source "$1"; [[ "$EM_CACHE" = "$BLR_FIXTURE_PRIVATE_CACHE" && "$BLR_EFFECTIVE_EM_CACHE" = "$BLR_FIXTURE_PRIVATE_CACHE" ]]' \
  _ "$SCRIPT_DIR/dependencies/scripts/dep_common.sh"
[[ -f "$dep_cache/.blr-runtime-cache-v1" && -d "$dep_cache/wasm-sysroot" ]]
[[ "$(cat "$sdk_cache/sentinel")" = fixture-sdk-cache ]]
printf 'DEPENDENCY_EM_CACHE_RESTORED_AFTER_SDK_ACTIVATION\n'

# CPython's documented shared sysroot is a child of its owned cache. The path
# guard must accept it, then reject an external symlink alias before any output.
cpy_cache="$tmp/cpython-cache"
cpy_sysroot="$cpy_cache/wasm-sysroot"
external_sysroot="$tmp/external-sysroot"
mkdir -p "$cpy_sysroot/lib" "$external_sysroot/lib" "$cpy_cache"
: > "$cpy_sysroot/lib/libexpat.a"
: > "$external_sysroot/lib/libexpat.a"
: > "$cpy_cache/.blr-runtime-cache-v1"
ln -s "$external_sysroot" "$cpy_cache/sysroot-alias"
missing_gcc="$tmp/missing-fixture-gcc"
# Only the host compiler pin is faked; other pin reads use the real interpreter.
cat > "$bin/python3" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "$*" in
  *'["host_tools"]'*) printf '%s\n' "${BLR_FIXTURE_MISSING_GCC:?}" ;;
  *) exec /usr/bin/env -u PYTHONHOME /usr/bin/python3 "$@" ;;
esac
SH
cat > "$bin/realpath" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
for arg in "$@"; do
  if [[ "$arg" = "${BLR_FIXTURE_MISSING_GCC:?}" ]]; then
    printf 'CPYTHON_NESTED_SYSROOT_PATH_GUARD_ACCEPTED\n' >&2
    exit 71
  fi
done
exec /usr/bin/realpath "$@"
SH
chmod +x "$bin/python3" "$bin/realpath"
export BLR_FIXTURE_MISSING_GCC="$missing_gcc"
if PATH="$bin:$PATH" PYTHONHOME="$tmp/cpython-3.13.17" EM_CACHE="$private_em_cache" \
  "$SCRIPT_DIR/python/build-cpython.sh" --cache-root "$cpy_cache" --emsdk "$sdk" \
  --sysroot "$cpy_sysroot" --native-only >"$tmp/cpython-nested.log" 2>&1; then
  printf 'CPython guard fixture did not stop at its compiler stub\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/cpython-nested.log")" = *CPYTHON_NESTED_SYSROOT_PATH_GUARD_ACCEPTED* ]]
[[ ! -e "$cpy_cache/python" ]]
printf 'CPYTHON_SHARED_SYSROOT_ACCEPTED_BEFORE_OUTPUT_CREATION\n'
if PATH="$bin:$PATH" EM_CACHE="$private_em_cache" \
  "$SCRIPT_DIR/python/build-cpython.sh" --cache-root "$cpy_cache" --emsdk "$sdk" \
  --sysroot "$cpy_cache/python/src/sysroot" --native-only >"$tmp/cpython-source-alias.log" 2>&1; then
  printf 'CPython sysroot overlap with build sources was accepted\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/cpython-source-alias.log")" = *'sysroot overlaps cpython-build-root'* ]]
[[ ! -e "$cpy_cache/python" ]]
printf 'CPYTHON_SYSROOT_SOURCE_OVERLAP_REJECTED_BEFORE_OUTPUT_CREATION\n'
mkdir -p "$cpy_cache/em-cache"
if PATH="$bin:$PATH" EM_CACHE="$cpy_cache/em-cache" \
  "$SCRIPT_DIR/python/build-cpython.sh" --cache-root "$cpy_cache" --emsdk "$sdk" \
  --sysroot "$cpy_sysroot" >"$tmp/cpython-cache-alias.log" 2>&1; then
  printf 'CPython EM_CACHE overlap was accepted\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/cpython-cache-alias.log")" = *'em-cache overlaps cache-root'* ]]
[[ ! -e "$cpy_cache/python" ]]
printf 'CPYTHON_EM_CACHE_OVERLAP_REJECTED_BEFORE_OUTPUT_CREATION\n'
if PATH="$bin:$PATH" EM_CACHE="$private_em_cache" \
  "$SCRIPT_DIR/python/build-cpython.sh" --cache-root "$cpy_cache" --emsdk "$sdk" \
  --sysroot "$cpy_cache/sysroot-alias" --native-only >"$tmp/cpython-alias.log" 2>&1; then
  printf 'CPython canonical sysroot alias was accepted\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/cpython-alias.log")" = *'sysroot must resolve inside the explicitly owned cache root'* ]]
[[ ! -e "$cpy_cache/python" ]]
printf 'CPYTHON_EXTERNAL_SYMLINK_SYSROOT_REJECTED_BEFORE_OUTPUT_CREATION\n'

# Bridge compilation reaches a stub cargo after the same nested sysroot passes.
# Cargo records EM_CACHE after the fake SDK overwrites it. A canonical external
# sysroot alias is rejected before creating bridge outputs.
bridge_cache="$tmp/bridge-cache"
bridge_sysroot="$bridge_cache/wasm-sysroot"
bridge_rust="$tmp/rust"
mkdir -p "$bridge_sysroot/include/python3.13" "$bridge_sysroot/lib" \
  "$bridge_rust/bin" "$bridge_rust/lib/rustlib/src/rust/library" "$bridge_cache"
: > "$bridge_sysroot/include/python3.13/pyconfig.h"
: > "$bridge_sysroot/lib/libpython3.13.a"
: > "$bridge_rust/lib/rustlib/src/rust/library/Cargo.lock"
: > "$bridge_cache/.blr-runtime-cache-v1"
cat > "$bridge_rust/bin/rustc" <<'SH'
#!/usr/bin/env bash
python3 -c 'import json,sys; print("rustc", json.load(open(sys.argv[1]))["rust"]["rustc_version"])' "$BLR_FIXTURE_PINS"
SH
cat > "$bridge_rust/bin/cargo" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" = --version ]]; then
  python3 -c 'import json,sys; print("cargo", json.load(open(sys.argv[1]))["rust"]["cargo_version"])' "$BLR_FIXTURE_PINS"
else
  printf '%s\n' "${EM_CACHE:?}" >> "${BLR_FIXTURE_CARGO_CACHE_LOG:?}"
  if [[ "${1:-}" = build ]]; then
    printf 'BRIDGE_COMPILE_STUB_REACHED\n' >&2
  fi
fi
SH
chmod +x "$bridge_rust/bin/rustc" "$bridge_rust/bin/cargo"
cargo_cache_log="$tmp/cargo-cache-log"
export BLR_FIXTURE_CARGO_CACHE_LOG="$cargo_cache_log"
if EM_CACHE="$private_em_cache" "$SCRIPT_DIR/build-bridge-staticlib.sh" \
  --cache-root "$bridge_cache" --emsdk "$sdk" --rust-root "$bridge_rust" \
  --sysroot "$bridge_sysroot" --jobs 1 >"$tmp/bridge-nested.log" 2>&1; then
  printf 'bridge compile stub unexpectedly produced an archive\n' >&2
  exit 1
fi
[[ -f "$bridge_cache/pyo3-wasm-cpython-config.txt" ]]
[[ "$(cat "$bridge_cache/bridge-staticlib-build.log")" = *BRIDGE_COMPILE_STUB_REACHED* ]]
while IFS= read -r selected; do [[ "$selected" = "$private_em_cache" ]]; done < "$cargo_cache_log"
[[ -s "$cargo_cache_log" ]]
printf 'BRIDGE_SHARED_SYSROOT_REACHED_COMPILE_STUB_WITH_PRIVATE_CACHE\n'
mkdir -p "$bridge_rust/em-cache"
before_cargo_calls="$(wc -l < "$cargo_cache_log")"
if EM_CACHE="$bridge_rust/em-cache" "$SCRIPT_DIR/build-bridge-staticlib.sh" \
  --cache-root "$bridge_cache" --emsdk "$sdk" --rust-root "$bridge_rust" \
  --sysroot "$bridge_sysroot" --jobs 1 >"$tmp/bridge-cache-alias.log" 2>&1; then
  printf 'bridge Rust-root EM_CACHE overlap was accepted\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/bridge-cache-alias.log")" = *'em-cache overlaps rust-root'* ]]
[[ "$(wc -l < "$cargo_cache_log")" = "$before_cargo_calls" ]]
printf 'BRIDGE_RUST_ROOT_EM_CACHE_OVERLAP_REJECTED_BEFORE_MUTATION\n'
if EM_CACHE="$private_em_cache" "$SCRIPT_DIR/build-bridge-staticlib.sh" \
  --cache-root "$bridge_cache" --emsdk "$sdk" --rust-root "$bridge_rust" \
  --sysroot "$external_sysroot" --jobs 1 >"$tmp/bridge-alias.log" 2>&1; then
  printf 'bridge external sysroot alias was accepted\n' >&2
  exit 1
fi
[[ "$(cat "$tmp/bridge-alias.log")" = *'sysroot must resolve inside the explicitly owned cache root'* ]]
printf 'BRIDGE_EXTERNAL_SYSROOT_REJECTED\n'
[[ "$(cat "$sdk_cache/sentinel")" = fixture-sdk-cache ]]
# The bridge receipt records the Rust trees the build observed; a pinned value written
# after the observation would overwrite it and make a foreign tree indistinguishable.
if grep -Eq 'p\["rust"\]\["(rust_lib_tree|rustlib_tree)_sha256"\]' "$SCRIPT_DIR/build-bridge-staticlib.sh"; then
  printf 'bridge receipt copies a pinned Rust tree hash instead of the observed one\n' >&2
  exit 1
fi
printf 'HEADLESS_RECIPE_GUARDS_OK\n'
