# CPython path privacy

`build-cpython.sh` configures the cross-built interpreter with the logical prefix
`/assets`. It installs through a fresh private `DESTDIR` stage, normalizes the
generated `_sysconfigdata` string values for the exact source, build, sysroot,
Emscripten, and selected `EM_CACHE` roots, then overlays the stage's `assets/` contents into the
owned sysroot. This keeps CPython's `include/` and `lib/` layout while avoiding
private host paths in the installed metadata.

The Emscripten compile flags map those same physical source/build/toolchain
roots to stable `/build/...`, `/toolchain/emsdk`, and `/toolchain/em-cache`
prefixes. The pinned `Makefile.pre.in` producer keeps GNU make's physical
`VPATH` for source prerequisites and gives `Modules/getpath.o` a separate
`PYTHON_GETPATH_VPATH` variable, set to `/build/cpython-src` for Wasm builds.
Native builds keep the physical default. Configure and install output remain under the private cache; only compiler-visible metadata
and CPython's runtime prefix use logical paths. The normalizer accepts the
generated one-assignment `build_time_vars` module only, preserves key order and
all value types, and fails when required roots are absent, no path value
changes, or a private host path remains. Root replacement observes path
boundaries, so a configured `/tmp/build` root cannot rewrite `/tmp/build-old`.

Run `bash web/runtime/python/build-cpython-paths-fixture-test.sh`,
`bash web/runtime/python/normalize-sysconfig-fixture-test.sh`, and
`bash web/runtime/python/path-remap-flags-fixture-test.sh` for focused schema,
entrypoint dependency paths and activation import, preservation, overlapping-root, path-with-spaces,
no-op, unknown-structure, prefix-sibling, unmapped-private-root (including
`-I`/`-L` values), and quoting checks. A fresh runtime build must still qualify the actual Wasm archive,
`_sysconfigdata`, stdlib imports, and Blender initialization.
