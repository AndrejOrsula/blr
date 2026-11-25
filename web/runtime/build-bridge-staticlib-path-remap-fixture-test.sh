#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/blr-bridge-path-remap.XXXXXX")"
trap 'rm -rf -- "$tmp"' EXIT

workspace="$tmp/source tree with spaces"
cache="$tmp/cache root with spaces"
sysroot="$cache/wasm-sysroot"
rust="$tmp/rust toolchain with spaces"
sdk="$tmp/emsdk sdk with spaces"
sdk_cache="$sdk/upstream/emscripten/cache"
em_cache="$tmp/em cache with spaces"
build_bin="$tmp/bin"
mkdir -p "$workspace/web/runtime" "$sysroot/include/python3.13" "$sysroot/lib" \
  "$rust/bin" "$rust/lib/rustlib/src/rust/library" "$sdk_cache" "$em_cache" "$build_bin"
cp "$SCRIPT_DIR/build-bridge-staticlib.sh" "$workspace/web/runtime/build-bridge-staticlib.sh"
cp "$SCRIPT_DIR/path_guard.sh" "$workspace/web/runtime/path_guard.sh"
cp "$SCRIPT_DIR/activate-emsdk.sh" "$workspace/web/runtime/activate-emsdk.sh"
printf '%s\n' '{"rust":{"rustc_version":"fixture","cargo_version":"fixture"}}' > "$workspace/web/runtime/pins.json"
: > "$cache/.blr-runtime-cache-v1"
: > "$sysroot/include/python3.13/pyconfig.h"
: > "$sysroot/lib/libpython3.13.a"
: > "$rust/lib/rustlib/src/rust/library/Cargo.lock"

cat > "$sdk/emsdk_env.sh" <<'SH'
export EM_CACHE="${BLR_FIXTURE_SDK_CACHE:?}"
export PATH="${BLR_FIXTURE_BIN:?}:$PATH"
SH
cat > "$build_bin/em-config" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" = CACHE ]] || exit 2
printf '%s\n' "${EM_CACHE:?}"
SH
cat > "$rust/bin/rustc" <<'SH'
#!/usr/bin/env bash
printf '%s\n' 'rustc fixture'
SH
cat > "$rust/bin/cargo" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" = --version ]]; then
  printf '%s\n' 'cargo fixture'
elif [[ "${1:-}" = build ]]; then
  printf '%s' "${CARGO_ENCODED_RUSTFLAGS:?}" > "${BLR_FIXTURE_ENCODED_FLAGS:?}"
  if [[ ${RUSTFLAGS+x} ]]; then
    printf '%s' "$RUSTFLAGS" > "${BLR_FIXTURE_PLAIN_FLAGS:?}"
  else
    printf '%s' unset > "${BLR_FIXTURE_PLAIN_FLAGS:?}"
  fi
  printf '%s\n' 'BRIDGE_FLAG_CAPTURE_REACHED_BUILD_STUB' >&2
  exit 86
fi
SH
chmod +x "$build_bin/em-config" "$rust/bin/rustc" "$rust/bin/cargo"

export BLR_FIXTURE_SDK_CACHE="$sdk_cache"
export BLR_FIXTURE_BIN="$build_bin"
export BLR_FIXTURE_ENCODED_FLAGS="$tmp/encoded-flags"
export BLR_FIXTURE_PLAIN_FLAGS="$tmp/plain-flags"
export RUSTFLAGS='-C panic=unwind --remap-path-prefix=/inherited/plain=/private/plain'
export CARGO_ENCODED_RUSTFLAGS=$'--remap-path-prefix=/inherited/encoded=/private/encoded\x1f-Cpanic=unwind'

set +e
EM_CACHE="$em_cache" "$workspace/web/runtime/build-bridge-staticlib.sh" \
  --cache-root "$cache" --emsdk "$sdk" --rust-root "$rust" \
  --sysroot "$sysroot" --jobs 1 --build-id flags-fixture \
  > "$tmp/build.log" 2>&1
rc=$?
set -e
if [[ "$rc" != 86 ]]; then
  cat "$tmp/build.log" >&2
fi
[[ "$rc" = 86 ]]
[[ "$(cat "$tmp/build.log")" = *BRIDGE_FLAG_CAPTURE_REACHED_BUILD_STUB* ]]
[[ "$(cat "$tmp/plain-flags")" = unset ]]

python3 - "$BLR_FIXTURE_ENCODED_FLAGS" "$workspace" "$cache" "$rust" <<'PY'
import pathlib
import sys

encoded_path, repo, cache, rust = sys.argv[1:]
encoded = pathlib.Path(encoded_path).read_bytes()
actual = encoded.split(b"\x1f")
expected = [
    b"-C",
    b"target-feature=+atomics,+bulk-memory,+mutable-globals",
    b"-C",
    b"panic=abort",
    f"--remap-path-prefix={repo}=/blr".encode(),
    f"--remap-path-prefix={cache}=/build".encode(),
    f"--remap-path-prefix={rust}=/rust".encode(),
]
if actual != expected:
    raise SystemExit(f"encoded Rust flags differ: {actual!r}")
if any(b"/inherited/" in flag or b"/private/" in flag for flag in actual):
    raise SystemExit("inherited Rust flags bypassed the maintained remaps")
print("BRIDGE_RUST_FLAGS_OVERRIDE_OK")
PY
