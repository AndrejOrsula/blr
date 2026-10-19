#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
source "$SCRIPT_DIR/path_guard.sh"

source_dir=""
output=""
cxx="${CXX:-/usr/bin/x86_64-linux-gnu-g++-11}"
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
[[ -x "$cxx" ]] || { echo "C++ compiler is not executable: $cxx" >&2; exit 2; }
expected_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$SCRIPT_DIR/pins.json")"
[[ "$(git -C "$source_dir" rev-parse HEAD)" = "$expected_revision" ]] || {
  printf 'host shader tool requires the pinned Blender revision %s\n' "$expected_revision" >&2
  exit 1
}
version="$("$cxx" --version | head -n 1)"
[[ "$version" = 'x86_64-linux-gnu-g++-11 (Ubuntu 11.4.0-1ubuntu1~22.04.3) 11.4.0' ]] || {
  printf 'unsupported host compiler: %s\n' "$version" >&2
  exit 1
}
shader_dir="$source_dir/source/blender/gpu/shader_tool"
mkdir -p "$(dirname "$output")"
"$cxx" \
  -std=c++20 -O2 -DNDEBUG -DWITH_ASSERT_ABORT \
  -D_FILE_OFFSET_BITS=64 -D_LARGEFILE64_SOURCE -D_LARGEFILE_SOURCE -D__LITTLE_ENDIAN__ \
  -include tuple \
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
def sha(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()
payload = {
    "schema": "blr-host-shader-tool-v1",
    "output": {"size": pathlib.Path(output).stat().st_size, "sha256": sha(output)},
    "source_revision": subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip(),
    "build_script_sha256": sha(script),
    "compiler_version": version,
    "compiler_sha256": sha(compiler),
}
with pathlib.Path(receipt).open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY
printf 'HOST_SHADER_TOOL_OK compiler=%s output=%s\n' "$version" "$output"
