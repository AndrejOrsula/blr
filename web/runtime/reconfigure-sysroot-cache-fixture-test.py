#!/usr/bin/env python3
"""Exercise sysroot-root invalidation of a reconfigured headless or GUI CMake cache."""

from __future__ import annotations

import importlib.util
import pathlib
import re
import tempfile

RUNTIME = pathlib.Path(__file__).resolve().parent
MODULE_PATH = RUNTIME / "reconfigure-sysroot-cache.py"
SPEC = importlib.util.spec_from_file_location("reconfigure_sysroot_cache", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
invalidate = MODULE.invalidate

OLD = "/fixture/cache/wasm-sysroot"
NEW = "/fixture/cache-v2/wasm-sysroot"
STALE = {
    "ZSTD_LIBRARY": f"ZSTD_LIBRARY:FILEPATH={OLD}/lib/libzstd.a",
    "ZSTD_LIBRARY-ADVANCED": "ZSTD_LIBRARY-ADVANCED:INTERNAL=1",
    "OpenImageIO_DIR": f"OpenImageIO_DIR:PATH={OLD}/lib/cmake/OpenImageIO",
    "PNG_LIBRARIES": f"PNG_LIBRARIES:INTERNAL={OLD}/lib/libpng.a;{OLD}/lib/libz.a",
    "FIND_PACKAGE_MESSAGE_DETAILS_ZSTD": (
        f"FIND_PACKAGE_MESSAGE_DETAILS_ZSTD:INTERNAL=[{OLD}/lib/libzstd.a][{OLD}/include][v()]"
    ),
    "PYTHON_LIBRARY": f"PYTHON_LIBRARY:FILEPATH={OLD}/lib/libpython3.13.a",
    "EXPAT_ROOT": f"EXPAT_ROOT:PATH={OLD}",
    "ZLIB_LDFLAGS": f"ZLIB_LDFLAGS:INTERNAL=-L{OLD}/lib;-lz",
    "ZLIB_CFLAGS": f"ZLIB_CFLAGS:INTERNAL=-I{OLD}/include",
    "ZLIB_CFLAGS_OTHER": f"ZLIB_CFLAGS_OTHER:INTERNAL=-isystem{OLD}/include/zlib",
    "ZLIB_RPATH": f"ZLIB_RPATH:INTERNAL=-Wl,-rpath,{OLD}/lib",
}
KEPT = {
    "CMAKE_HOME_DIRECTORY": "CMAKE_HOME_DIRECTORY:INTERNAL=/fixture/blender",
    "WITH_CYCLES": "WITH_CYCLES:BOOL=OFF",
    "BLR_RUNTIME_CACHE_ROOT": "BLR_RUNTIME_CACHE_ROOT:PATH=/fixture/cache",
    "LOOKALIKE_DIR": f"LOOKALIKE_DIR:PATH={OLD}2/lib/cmake",
    "LOOKALIKE_LIBRARY": f"LOOKALIKE_LIBRARY:FILEPATH={OLD}-other/lib/libx.a",
    "NESTED_DIR": f"NESTED_DIR:PATH=/work{OLD}/lib/cmake/Nested",
    "NESTED_OPTION_DIR": f"NESTED_OPTION_DIR:PATH=/work-isystem{OLD}/lib",
    "SIBLING_LIBRARY": f"SIBLING_LIBRARY:FILEPATH={OLD}@backup/lib/libx.a",
    "SIBLING_TILDE_DIR": f"SIBLING_TILDE_DIR:PATH={OLD}~/lib",
}


def cache_text(root: str, find_root: str | None = None) -> str:
    lines = ["# This is the CMakeCache file.", "", "########################", ""]
    lines += [f"CMAKE_PREFIX_PATH:UNINITIALIZED={root}", ""]
    lines += [f"CMAKE_FIND_ROOT_PATH:UNINITIALIZED={find_root or root}", ""]
    for line in [*STALE.values(), *KEPT.values()]:
        lines += ["//Fixture help string", line, ""]
    return "\n".join(lines) + "\n"


def keys(text: str) -> dict[str, str]:
    found: dict[str, str] = {}
    for line in text.splitlines():
        if line and not line.startswith(("#", "//")) and ":" in line and "=" in line:
            found[line.split(":", 1)[0]] = line
    return found


def expect_invalidation(cache: pathlib.Path) -> None:
    removed = invalidate(cache, pathlib.Path(NEW))
    if sorted(removed) != sorted(STALE):
        raise SystemExit(f"unexpected invalidated entries: {sorted(removed)}")
    text = cache.read_text(encoding="utf-8")
    entries = keys(text)
    for key, line in KEPT.items():
        if entries.get(key) != line:
            raise SystemExit(f"unrelated cache entry changed: {key}")
    for key in STALE:
        if key in entries:
            raise SystemExit(f"stale sysroot entry survived: {key}")
    for key in ("CMAKE_PREFIX_PATH", "CMAKE_FIND_ROOT_PATH"):
        if entries.get(key) != f"{key}:UNINITIALIZED={NEW}":
            raise SystemExit(f"sysroot record was not moved to the new root: {key}")
    stale_path = (
        r"(?:^|[=;\[,])(?:--?[A-Za-z][\w-]*)?" + re.escape(OLD) + r"(?=$|[/;\]])"
    )
    if re.search(stale_path, text, re.M):
        raise SystemExit("an old sysroot path remains in the cache")
    if text.count("//Fixture help string") != len(KEPT):
        raise SystemExit("help strings of invalidated entries were kept")


def expect_configure_invokes_helper(
    name: str, flag: str, helper: str, verifier: str
) -> None:
    script = (RUNTIME / name).read_text(encoding="utf-8")
    call = (
        f"if {flag}; then\n"
        f'  python3 "{helper}" \\\n'
        '    --cache "$build_dir/CMakeCache.txt" --sysroot "$sysroot"\n'
        "fi\n"
    )
    if script.count(call) != 1:
        raise SystemExit(f"{name} does not invalidate the cache on reconfigure")
    cmake = re.search(r"(?m)^if (?:[A-Z_][A-Z0-9_]*=.* )?cmake \\\n", script)
    if cmake is None:
        raise SystemExit(f"{name} has no conditional cmake configure invocation")
    if not script.index(verifier) < script.index(call) < cmake.start():
        raise SystemExit(
            f"{name}: cache invalidation must follow verification and precede cmake"
        )


def main() -> int:
    with tempfile.TemporaryDirectory(prefix="blr-sysroot-cache-fixture-") as temp:
        cache = pathlib.Path(temp) / "CMakeCache.txt"
        same = cache_text(NEW)
        cache.write_text(same, encoding="utf-8")
        if (
            invalidate(cache, pathlib.Path(NEW))
            or cache.read_text(encoding="utf-8") != same
        ):
            raise SystemExit("same-root reconfigure changed the cache")
        cache.write_text(cache_text(OLD), encoding="utf-8")
        expect_invalidation(cache)
        after = cache.read_text(encoding="utf-8")
        if (
            invalidate(cache, pathlib.Path(NEW))
            or cache.read_text(encoding="utf-8") != after
        ):
            raise SystemExit("a second reconfigure for the new root changed the cache")
        for label, rejected in (
            ("unrecorded", "WITH_CYCLES:BOOL=OFF\n"),
            ("multi-root", cache_text(f"{OLD};/fixture/tool-prefix")),
            ("mismatched", cache_text(OLD, "/fixture/other-root")),
        ):
            cache.write_text(rejected, encoding="utf-8")
            try:
                invalidate(cache, pathlib.Path(NEW))
            except ValueError:
                pass
            else:
                raise SystemExit(f"a {label} sysroot record was accepted")
            if cache.read_text(encoding="utf-8") != rejected:
                raise SystemExit(f"a rejected {label} cache was modified")
    expect_configure_invokes_helper(
        "configure-blender.sh",
        "(( reconfigure ))",
        "$SCRIPT_DIR/reconfigure-sysroot-cache.py",
        "verify-dependencies.sh",
    )
    expect_configure_invokes_helper(
        "gui/configure-gui.sh",
        "((reuse_build_dir))",
        "$TOOLS_DIR/../reconfigure-sysroot-cache.py",
        "verify-archive-inputs.py",
    )
    print(
        "BLENDER_SYSROOT_CACHE_FIXTURE_OK same=keep changed=invalidate"
        " unrecorded=reject multi-root=reject mismatched=reject"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
