#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
source "$SCRIPT_DIR/path_guard.sh"

source_dir=""
output=""
cxx="${CXX:-/usr/bin/g++-14}"
while (($#)); do
  case "$1" in
    --source-dir) source_dir="${2:?}"; shift 2 ;;
    --output) output="${2:?}"; shift 2 ;;
    --cxx) cxx="${2:?}"; shift 2 ;;
    -h|--help)
      printf '%s\n' 'Usage: build-host-shader-tool.sh --source-dir DIR --output ABSENT_FILE [--cxx FILE]'
      exit 0
      ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
[[ -n "$source_dir" && -n "$output" ]] || { echo 'source-dir and output are required' >&2; exit 2; }
source_dir="$(blr_runtime_require_outside_checkout "$source_dir" source-dir "$REPO_ROOT")"
output="$(blr_runtime_require_outside_checkout "$output" output "$REPO_ROOT")"
[[ ! -e "$output" ]] || { echo 'output must not already exist' >&2; exit 2; }
blr_runtime_require_not_within "$output" output "$source_dir" >/dev/null
"$SCRIPT_DIR/verify-patched-source.sh" "$source_dir"
receipt="$output.receipt.json"
[[ ! -e "$receipt" ]] || { echo "refusing to overwrite receipt: $receipt" >&2; exit 2; }
cxx_path="$(type -P -- "$cxx" || true)"
[[ -n "$cxx_path" && -x "$cxx_path" ]] || { echo "C++ compiler is not executable or not on PATH: $cxx" >&2; exit 2; }
cxx="$cxx_path"
expected_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$SCRIPT_DIR/pins.json")"
[[ "$(git -C "$source_dir" rev-parse HEAD)" = "$expected_revision" ]] || {
  printf 'host shader tool requires the pinned Blender revision %s\n' "$expected_revision" >&2
  exit 1
}
compiler_pin="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["shader_compiler"]["path"])' "$SCRIPT_DIR/pins.json")"
expected_compiler_sha="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["shader_compiler"]["sha256"])' "$SCRIPT_DIR/pins.json")"
expected_compiler_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["shader_compiler"]["version"])' "$SCRIPT_DIR/pins.json")"
[[ "$(realpath -e -- "$cxx")" = "$(realpath -e -- "$compiler_pin")" ]] || {
  printf 'unexpected host shader compiler path: %s\n' "$cxx" >&2
  exit 1
}
compiler_sha="$(sha256sum "$cxx" | cut -d ' ' -f1)"
version="$("$cxx" --version | head -n 1)"
version_number="$("$cxx" -dumpfullversion -dumpversion)"
version_major="${version_number%%.*}"
target="$("$cxx" -dumpmachine)"
[[ "$compiler_sha" = "$expected_compiler_sha" && "$version" = "$expected_compiler_version" && "$version" = *g++* && "$version_major" =~ ^[0-9]+$ && "$version_major" -ge 14 && "$target" = x86_64-*linux-gnu ]] || {
  printf 'unsupported pinned host shader compiler: %s (%s, %s; sha256=%s)\n' "$version" "$version_number" "$target" "$compiler_sha" >&2
  exit 1
}
shader_dir="$source_dir/source/blender/gpu/shader_tool"
mkdir -p "$(dirname "$output")"
"$cxx" \
  -std=c++20 -O2 -DNDEBUG -DWITH_ASSERT_ABORT -static \
  -D_FILE_OFFSET_BITS=64 -D_LARGEFILE64_SOURCE -D_LARGEFILE_SOURCE -D__LITTLE_ENDIAN__ \
  -I "$shader_dir" -I "$shader_dir/bsl" -I "$shader_dir/lexit" \
  -include tuple \
  "$shader_dir/ast.cc" \
  "$shader_dir/attribute.cc" \
  "$shader_dir/enum.cc" \
  "$shader_dir/flow_control.cc" \
  "$shader_dir/function.cc" \
  "$shader_dir/grammar.cc" \
  "$shader_dir/intermediate.cc" \
  "$shader_dir/metadata.cc" \
  "$shader_dir/namespace.cc" \
  "$shader_dir/processor.cc" \
  "$shader_dir/resource_table.cc" \
  "$shader_dir/shader_tool.cc" \
  "$shader_dir/string.cc" \
  "$shader_dir/struct.cc" \
  "$shader_dir/template.cc" \
  "$shader_dir/union.cc" \
  "$shader_dir/bsl/codegen.cc" \
  "$shader_dir/bsl/constructor.cc" \
  "$shader_dir/bsl/grammar.cc" \
  "$shader_dir/bsl/operator.cc" \
  "$shader_dir/bsl/resource.cc" \
  "$shader_dir/bsl/symbol.cc" \
  "$shader_dir/bsl/symbol_class.cc" \
  "$shader_dir/bsl/symbol_function.cc" \
  "$shader_dir/bsl/symbol_scope.cc" \
  "$shader_dir/bsl/symbol_table.cc" \
  "$shader_dir/bsl/symbol_template.cc" \
  "$shader_dir/bsl/symbol_variable.cc" \
  "$shader_dir/bsl/type_checker.cc" \
  "$shader_dir/lexit/lexit.cc" \
  -o "$output"
[[ -s "$output" && -x "$output" ]] || { echo 'host shader tool was not produced' >&2; exit 1; }
python3 - "$output" "$receipt" "$source_dir" "$cxx" "$version" "$SCRIPT_DIR/build-host-shader-tool.sh" <<'PY'
import hashlib
import json
import pathlib
import subprocess
import sys

output, receipt, source, compiler, version, script = sys.argv[1:]
pins = json.loads((pathlib.Path(script).parent / "pins.json").read_text())
def sha(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()
compiler_pin = pins["host_tools"]["shader_compiler"]
tool_pin = pins["host_tools"]["shader_tool"]
if sha(compiler) != compiler_pin["sha256"] or version != compiler_pin["version"]:
    raise SystemExit("host shader compiler changed during the build")
if sha(output) != tool_pin["sha256"]:
    raise SystemExit("static host shader output differs from its pinned digest")
payload = {
    "schema": "blr-host-shader-tool-v1",
    "output": {"size": pathlib.Path(output).stat().st_size, "sha256": sha(output)},
    "source_revision": subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip(),
    "build_script_sha256": sha(script),
    "compiler_version": version,
    "compiler_path": compiler,
    "compiler_sha256": sha(compiler),
}
with pathlib.Path(receipt).open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY
printf 'HOST_SHADER_TOOL_OK compiler=%s output=%s\n' "$version" "$output"
