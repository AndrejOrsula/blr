#!/usr/bin/env bash
set -euo pipefail
unset BASH_ENV ENV CDPATH MAKEFLAGS GNUMAKEFLAGS MAKEFILES MFLAGS MAKELEVEL

python_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
runtime_dir="$(cd "$python_dir/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT
fixture_runtime="$tmp/runtime"
fixture_python="$fixture_runtime/python"
mkdir -p "$fixture_python"
cp -- "$python_dir/build-cpython.sh" "$fixture_python/"
cp -- "$python_dir/path-remap-flags.sh" "$fixture_python/"
cp -- "$python_dir/normalize_sysconfig.py" "$fixture_python/"
cp -- "$runtime_dir/path_guard.sh" "$runtime_dir/activate-emsdk.sh" \
  "$runtime_dir/pins.json" "$fixture_runtime/"

(cd / && bash "$fixture_python/build-cpython.sh" --help >/dev/null)
printf '%s\n' 'CPYTHON_ENTRYPOINT_PATHS_OK complete-dependencies=resolved'

rm -- "$fixture_python/path-remap-flags.sh"
if (cd / && bash "$fixture_python/build-cpython.sh" --help) >"$tmp/missing.out" 2>&1; then
  echo 'entrypoint accepted a missing CPython recipe dependency' >&2
  exit 1
fi
if ! grep -Fq 'missing CPython recipe dependency:' "$tmp/missing.out" ||
  ! grep -Fq "$fixture_python/path-remap-flags.sh" "$tmp/missing.out"; then
  cat "$tmp/missing.out" >&2
  echo 'entrypoint did not identify the missing recipe dependency' >&2
  exit 1
fi
printf '%s\n' 'CPYTHON_ENTRYPOINT_PATHS_NEGATIVE_OK missing-remap-helper=blocked-before-build'

cp -- "$python_dir/build-cpython.sh" "$fixture_python/build-cpython.sh"
cp -- "$python_dir/path-remap-flags.sh" "$fixture_python/"
# Keep the replacement literal so the copied source directive is deliberately corrupted.
# shellcheck disable=SC2016
sed -i 's|source "$activate_emsdk"|source "$SCRIPT_DIR/../activate-emsdk.sh"|' \
  "$fixture_python/build-cpython.sh"
if (cd / && bash "$fixture_python/build-cpython.sh" --help) >"$tmp/bad-import.out" 2>&1; then
  echo 'entrypoint accepted a bad activation-helper source directive' >&2
  exit 1
fi
if ! grep -Fq "$fixture_runtime/../activate-emsdk.sh" "$tmp/bad-import.out"; then
  cat "$tmp/bad-import.out" >&2
  echo 'entrypoint failure did not identify the bad activation-helper source directive' >&2
  exit 1
fi
printf '%s\n' 'CPYTHON_ENTRYPOINT_PATHS_NEGATIVE_OK bad-activation-import=blocked-before-help'

# The patterns match the recipe's literal shell text, so they must not expand here.
# shellcheck disable=SC2016
if ! grep -Fq '"$emsdk/upstream/bin/llvm-ar" t "$sysroot/lib/libpython3.13.a"' \
  "$python_dir/build-cpython.sh"; then
  echo 'CPython archive audit does not use llvm-ar from the selected SDK' >&2
  exit 1
fi
if grep -Eq -e '(^|[[:space:]])llvm-ar[[:space:]]+t[[:space:]]' "$python_dir/build-cpython.sh"; then
  echo 'CPython archive audit uses an unqualified llvm-ar from PATH' >&2
  exit 1
fi
printf '%s\n' 'CPYTHON_ENTRYPOINT_PATHS_OK archive-audit=selected-sdk-llvm-ar'

# shellcheck disable=SC2016
for make_line in \
  'emmake make -j"$jobs" PYTHON_GETPATH_VPATH=/build/cpython-src' \
  'emmake make install PYTHON_GETPATH_VPATH=/build/cpython-src'; do
  if ! grep -Fq "$make_line" "$python_dir/build-cpython.sh"; then
    printf 'CPython Wasm make invocation omits logical VPATH: %s\n' "$make_line" >&2
    exit 1
  fi
done
# shellcheck disable=SC2016
if grep -Eq 'emmake make -j"\$jobs"[[:space:]]+VPATH=' "$python_dir/build-cpython.sh" ||
  grep -Eq 'emmake make install[[:space:]]+VPATH=' "$python_dir/build-cpython.sh"; then
  echo 'CPython Wasm make invocation overrides physical GNU make VPATH' >&2
  exit 1
fi

# Execute the exact embedded producer block against a synthetic copy of the
# pinned template. The test also asserts physical make VPATH remains defaulted.
python3 - "$python_dir/build-cpython.sh" "$tmp" <<'PY'
import pathlib
import re
import subprocess
import sys

script = pathlib.Path(sys.argv[1]).read_text()
tmp = pathlib.Path(sys.argv[2])
match = re.search(
    r"# CPYTHON_GETPATH_PATCH_BEGIN\n(?P<body>.*?)\n# CPYTHON_GETPATH_PATCH_END",
    script,
    re.DOTALL,
)
if match is None:
    raise SystemExit("embedded getpath producer block missing")
template = tmp / "Makefile.pre.in"
template.write_bytes(
    b"VPATH=\t\t@srcdir@\n"
    b"Modules/getpath.o: Modules/getpath.c\n"
    b"\t\t-DVPATH='\"$(VPATH)\"' \\\n"
)
producer = tmp / "producer.py"
producer.write_text(match.group("body") + "\n")
result = subprocess.run(
    [sys.executable, str(producer), str(template)], text=True, capture_output=True
)
if result.returncode != 0 or "CPYTHON_GETPATH_VPATH_PATCHED" not in result.stdout:
    raise SystemExit(result.stderr or "embedded getpath producer failed")
patched = template.read_text()
if "VPATH=\t\t@srcdir@\nPYTHON_GETPATH_VPATH= $(VPATH)\n" not in patched:
    raise SystemExit("physical GNU make VPATH default changed")
if "-DVPATH='\"$(PYTHON_GETPATH_VPATH)\"'" not in patched:
    raise SystemExit("getpath compile macro does not use its isolated logical setting")

# Independent root behavior: with make's real VPATH preserved, source
# prerequisites resolve from the physical directory while the command macro
# uses its separate logical argument.
src = tmp / "source"
build = tmp / "build"
src.mkdir()
build.mkdir()
(src / "dep.c").write_text("int dep;\n")
(build / "Makefile").write_text(
    "VPATH = " + str(src) + "\n"
    "PYTHON_GETPATH_VPATH = $(VPATH)\n"
    "target.o: dep.c\n"
    "\t@printf '%s\\n' '$(VPATH)' '$(PYTHON_GETPATH_VPATH)'\n"
)
made = subprocess.run(
    ["make", "-n", "target.o", "PYTHON_GETPATH_VPATH=/build/cpython-src"],
    cwd=build,
    text=True,
    capture_output=True,
)
if made.returncode != 0 or str(src) not in made.stdout or "/build/cpython-src" not in made.stdout:
    raise SystemExit(made.stderr or "physical make VPATH and logical macro did not coexist")

# Red controls: reject a changed source template shape and a global VPATH
# override in the actual entrypoint.
template.write_text(template.read_text().replace("VPATH=\t\t@srcdir@", "VPATH=@srcdir@"))
bad = subprocess.run(
    [sys.executable, str(producer), str(template)], text=True, capture_output=True
)
if bad.returncode == 0:
    raise SystemExit("producer accepted an unknown Makefile.pre.in shape")
if re.search(r"(?:make(?: install)?(?: -j\"\$jobs\")?)\s+VPATH=", script):
    raise SystemExit("entrypoint globally overrides GNU make VPATH")
print("CPYTHON_GETPATH_VPATH_FIXTURE_OK embedded-producer=green physical-make-vpath=preserved")
print("CPYTHON_GETPATH_VPATH_FIXTURE_NEGATIVE_OK template-shape=blocked global-vpath=blocked")
PY
printf '%s\n' 'CPYTHON_ENTRYPOINT_PATHS_OK getpath-vpath=logical-at-macro'
