#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
normalizer="$SCRIPT_DIR/normalize_sysconfig.py"
fixture_root="$(mktemp -d "${TMPDIR:-/tmp}/blr-cpython-path-fixture.XXXXXXXX")"
trap 'rm -rf -- "$fixture_root"' EXIT

cache_root="$fixture_root/cache with spaces"
python_root="$cache_root/python-build"
source_root="$python_root/source"
wasm_root="$python_root/wasm"
native_root="$python_root/native"
sysroot="$cache_root/sysroot"
emsdk="$fixture_root/sdk"
em_cache="$fixture_root/emscripten-cache"
module="$fixture_root/_sysconfigdata_fixture.py"

python3 - "$module" "$source_root" "$wasm_root" "$native_root" "$sysroot" "$emsdk" "$cache_root" "$em_cache" <<'PY'
import pathlib
import sys

module, source, wasm, native, sysroot, emsdk, cache, em_cache = map(pathlib.Path, sys.argv[1:])
module.write_text(
    "build_time_vars = "
    + repr(
        {
            "srcdir": str(source / "Modules"),
            "abs_builddir": str(wasm / "build"),
            "BUILD_PYTHON": str(native / "python"),
            "prefix": str(sysroot),
            "CC": str(emsdk / "upstream" / "emscripten" / "emcc"),
            "CONFIG_ARGS": (
                f"--prefix={sysroot} --with-build-python={native / 'python'} "
                f"--with-pkg-config-libdir={em_cache / 'sysroot/local/lib/pkgconfig'} "
                f"--with-pkg-config-libdir={em_cache / 'sysroot/lib/pkgconfig'}"
            ),
            "plain": "preserve this unrelated value",
            "number": 17,
            "enabled": True,
            "tokens": ("stable", 3),
            "cache_parent_only": str(cache / "sentinel"),
            "generic_logical_path": "/build/cpython-api/include",
        }
    )
    + "\n",
    encoding="utf-8",
)
PY

module_without_em_cache_map="$fixture_root/_sysconfigdata_missing_em_cache_map.py"
cp -- "$module" "$module_without_em_cache_map"
args_without_em_cache_map=()
for mapping in \
  "$source_root=/build/cpython-src" \
  "$wasm_root=/build/cpython-wasm" \
  "$native_root=/build/cpython-native" \
  "$sysroot=/assets" \
  "$emsdk=/toolchain/emsdk" \
  "$python_root=/build/cpython" \
  "$cache_root=/build/cache"; do
  args_without_em_cache_map+=(--map "$mapping")
done
for required in "$source_root" "$wasm_root" "$native_root" "$sysroot" "$emsdk"; do
  args_without_em_cache_map+=(--expect-root "$required")
done
if python3 "$normalizer" "$module_without_em_cache_map" \
  "${args_without_em_cache_map[@]}" >"$fixture_root/missing-em-cache-map.out" 2>&1; then
  echo 'selected EM_CACHE paths passed without an explicit normalization map' >&2
  exit 1
fi
grep -Fq 'unmapped private host paths remain' "$fixture_root/missing-em-cache-map.out"
grep -Fq "$em_cache/sysroot/local/lib/pkgconfig" "$fixture_root/missing-em-cache-map.out"
cmp -- "$module" "$module_without_em_cache_map"
printf '%s\n' 'CPYTHON_SYSCONFIG_EM_CACHE_NEGATIVE_OK selected-cache=must-map-both-pkgconfig-roots'

maps=(
  "$source_root=/build/cpython-src"
  "$wasm_root=/build/cpython-wasm"
  "$native_root=/build/cpython-native"
  "$sysroot=/assets"
  "$em_cache=/toolchain/em-cache"
  "$emsdk=/toolchain/emsdk"
  "$python_root=/build/cpython"
  "$cache_root=/build/cache"
)
args=()
for mapping in "${maps[@]}"; do args+=(--map "$mapping"); done
for required in "$source_root" "$wasm_root" "$native_root" "$sysroot" "$em_cache" "$emsdk"; do
  args+=(--expect-root "$required")
done
python3 "$normalizer" "$module" "${args[@]}"
python3 - "$module" "$source_root" "$wasm_root" "$native_root" "$sysroot" "$emsdk" "$cache_root" "$em_cache" <<'PY'
import ast
import pathlib
import sys

module, source, wasm, native, sysroot, emsdk, cache, em_cache = sys.argv[1:]
values = ast.literal_eval(ast.parse(pathlib.Path(module).read_text()).body[0].value)
expected = {
    "srcdir": "/build/cpython-src/Modules",
    "abs_builddir": "/build/cpython-wasm/build",
    "BUILD_PYTHON": "/build/cpython-native/python",
    "prefix": "/assets",
    "CC": "/toolchain/emsdk/upstream/emscripten/emcc",
    "CONFIG_ARGS": (
        "--prefix=/assets --with-build-python=/build/cpython-native/python "
        "--with-pkg-config-libdir=/toolchain/em-cache/sysroot/local/lib/pkgconfig "
        "--with-pkg-config-libdir=/toolchain/em-cache/sysroot/lib/pkgconfig"
    ),
    "plain": "preserve this unrelated value",
    "number": 17,
    "enabled": True,
    "tokens": ("stable", 3),
    "cache_parent_only": "/build/cache/sentinel",
    "generic_logical_path": "/build/cpython-api/include",
}
assert values == expected, values
assert list(values) == list(expected), "key order changed"
assert {key: type(value) for key, value in values.items()} == {
    "srcdir": str,
    "abs_builddir": str,
    "BUILD_PYTHON": str,
    "prefix": str,
    "CC": str,
    "CONFIG_ARGS": str,
    "plain": str,
    "number": int,
    "enabled": bool,
    "tokens": tuple,
    "cache_parent_only": str,
    "generic_logical_path": str,
}, "value types changed"
for private in (source, wasm, native, sysroot, emsdk, cache, em_cache):
    assert all(private not in value for value in values.values() if isinstance(value, str)), private
print("CPYTHON_SYSCONFIG_FIXTURE_OK keys=12 types=preserved overlap=preserved spaces=preserved generic-path=preserved")
PY

# Fail closed when CPython changes the generated module structure.
bad_module="$fixture_root/_sysconfigdata_unknown.py"
printf '%s\n' 'build_time_vars = {}' 'extra = 1' > "$bad_module"
if python3 "$normalizer" "$bad_module" --map "$fixture_root=/build/fixture" >"$fixture_root/unknown.out" 2>&1; then
  echo 'unknown generated module structure was accepted' >&2
  exit 1
fi
grep -Eq 'expected one assignment to build_time_vars' "$fixture_root/unknown.out"

# Fail closed when expected private paths were absent and no rewrite occurred.
noop_module="$fixture_root/_sysconfigdata_noop.py"
printf '%s\n' "build_time_vars = {'prefix': '/assets', 'count': 4}" > "$noop_module"
if python3 "$normalizer" "$noop_module" --map "$fixture_root=/build/fixture" --expect-root "$fixture_root" >"$fixture_root/noop.out" 2>&1; then
  echo 'missing expected normalization was accepted' >&2
  exit 1
fi
grep -Eq 'expected private path values' "$fixture_root/noop.out"
grep -Eq "'prefix': '/assets'" "$noop_module"
grep -Eq "'count': 4" "$noop_module"

# A configured path must end at a path boundary. A sibling prefix is not a
# replacement, and its remaining private path must block packaging.
sibling_root="$fixture_root/known"
sibling_module="$fixture_root/_sysconfigdata_sibling.py"
python3 - "$sibling_module" "$sibling_root" <<'PY'
import pathlib
import sys

module, root = sys.argv[1:]
pathlib.Path(module).write_text(
    f"build_time_vars = {{'known': {root + '/file'!r}, 'sibling': {root + '-sibling/file'!r}}}\n",
    encoding="utf-8",
)
PY
if python3 "$normalizer" "$sibling_module" --map "$sibling_root=/build/known" \
  --expect-root "$sibling_root" >"$fixture_root/sibling.out" 2>&1; then
  echo 'unmapped private sibling path was accepted' >&2
  exit 1
fi
python3 - "$fixture_root/sibling.out" "$sibling_module" "$sibling_root" <<'PY'
import ast
import pathlib
import sys

diagnostic, module, root = map(pathlib.Path, sys.argv[1:])
message = diagnostic.read_text()
expected_sibling = str(root) + "-sibling/file"
assert "unmapped private host paths remain" in message
assert f"sibling={expected_sibling}" in message, message
assert "/build/known-sibling/file" not in message
values = ast.literal_eval(ast.parse(module.read_text()).body[0].value)
assert values == {"known": str(root) + "/file", "sibling": expected_sibling}
print("CPYTHON_SYSCONFIG_SIBLING_NEGATIVE_OK mapped-prefix=boundary-checked private-sibling=blocked")
PY

unmapped_module="$fixture_root/_sysconfigdata_unmapped.py"
python3 - "$unmapped_module" "$sibling_root" <<'PY'
import pathlib
import sys

module, root = sys.argv[1:]
pathlib.Path(module).write_text(
    f"build_time_vars = {{'known': {root + '/file'!r}, 'unexpected': '/tmp/unmapped-private-root/file'}}\n",
    encoding="utf-8",
)
PY
if python3 "$normalizer" "$unmapped_module" --map "$sibling_root=/build/known" \
  --expect-root "$sibling_root" >"$fixture_root/unmapped.out" 2>&1; then
  echo 'unexpected private host path was accepted' >&2
  exit 1
fi
grep -Fq "unexpected=/tmp/unmapped-private-root/file" "$fixture_root/unmapped.out"
grep -Fq '/tmp/unmapped-private-root/file' "$unmapped_module"

flags_module="$fixture_root/_sysconfigdata_unmapped_flags.py"
python3 - "$flags_module" "$sibling_root" <<'PY'
import pathlib
import sys

module, root = sys.argv[1:]
pathlib.Path(module).write_text(
    f"build_time_vars = {{'known': {root + '/file'!r}, 'flags': '-I/tmp/unmapped-private-root/include -L/tmp/unmapped-private-root/lib'}}\n",
    encoding="utf-8",
)
PY
if python3 "$normalizer" "$flags_module" --map "$sibling_root=/build/known" \
  --expect-root "$sibling_root" >"$fixture_root/flags.out" 2>&1; then
  echo 'option-prefixed private host paths were accepted' >&2
  exit 1
fi
grep -Fq 'flags=/tmp/unmapped-private-root/include' "$fixture_root/flags.out"
grep -Fq '/tmp/unmapped-private-root/lib' "$fixture_root/flags.out"
grep -Fq -- '-I/tmp/unmapped-private-root/include -L/tmp/unmapped-private-root/lib' "$flags_module"

echo 'CPYTHON_SYSCONFIG_NEGATIVES_OK unknown-structure=noop=prefix-sibling=unmapped-root=option-paths'

# Build-only text metadata (the installed Makefile, config.c and python-config) uses the same maps.
makefile="$fixture_root/Makefile"
config_script="$fixture_root/python3.13-config"
printf 'srcdir=\t\t%s\nCFLAGS=-ffile-prefix-map=%s=/build/cpython-src -I%s/include\n' \
  "$source_root" "$source_root" "$sysroot" > "$makefile"
printf '#!/bin/sh\necho "-I%s/include/python3.13"\n' "$sysroot" > "$config_script"
chmod 755 "$config_script"
python3 "$normalizer" --text "$makefile" --text "$config_script" \
  --map "$cache_root=/build/cache" --map "$source_root=/build/cpython-src" \
  --map "$sysroot=/assets" >"$fixture_root/text.out"
grep -Fq 'CPYTHON_TEXT_METADATA_NORMALIZED files=2 roots=3' "$fixture_root/text.out"
[[ "$(cat "$makefile")" = "$(printf 'srcdir=\t\t/build/cpython-src\nCFLAGS=-ffile-prefix-map=/build/cpython-src=/build/cpython-src -I/assets/include')" ]]
[[ "$(cat "$config_script")" = "$(printf '#!/bin/sh\necho "-I/assets/include/python3.13"')" ]]
[[ "$(stat -c %a "$config_script")" = 755 ]]
if python3 "$normalizer" --text "$makefile" --map "$cache_root=/build/cache" \
  >"$fixture_root/text-noop.out" 2>&1; then
  echo 'text metadata without private paths was accepted' >&2
  exit 1
fi
grep -Fq 'no normalization occurred' "$fixture_root/text-noop.out"
printf 'a=%s/x\nb=/tmp/unmapped-private-root/y\n' "$sysroot" > "$makefile"
if python3 "$normalizer" --text "$makefile" --map "$sysroot=/assets" \
  >"$fixture_root/text-unmapped.out" 2>&1; then
  echo 'text metadata with an unmapped private path was accepted' >&2
  exit 1
fi
grep -Fq '/tmp/unmapped-private-root/y' "$fixture_root/text-unmapped.out"
grep -Fq "$sysroot/x" "$makefile"
if python3 "$normalizer" "$module" --text "$makefile" --map "$sysroot=/assets" \
  >"$fixture_root/text-mixed.out" 2>&1; then
  echo 'text mode combined with a sysconfig module was accepted' >&2
  exit 1
fi
echo 'CPYTHON_TEXT_METADATA_FIXTURE_OK files=2 mode=preserved negatives=3'
