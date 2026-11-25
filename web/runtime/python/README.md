# CPython path privacy

`build-cpython.sh` configures the cross-built interpreter with the logical prefix `/assets`. It
installs through a fresh private `DESTDIR` stage, normalizes the generated `_sysconfigdata` string
values for the exact source, build, sysroot, Emscripten, and selected `EM_CACHE` roots, then
overlays the stage's `assets/` contents into the owned sysroot. This keeps CPython's `include/` and
`lib/` layout while avoiding private host paths in the installed metadata.

The active input is CPython 3.13.18 from
`https://www.python.org/ftp/python/3.13.18/Python-3.13.18.tar.xz`, SHA-256
`abb0102e6d4ae027509bcb82327d9dd85515b44a3ba8ad538cfc5e9847029f68`. Its pinned
`source_date_epoch` is `1792953083`, the maximum member timestamp in that source archive.

The Emscripten compile flags map those same physical source/build/toolchain roots to stable
`/build/...`, `/toolchain/emsdk`, and `/toolchain/em-cache` prefixes. Clang and GCC apply the last
matching `-ffile-prefix-map`, so the caller lists a parent root before the roots nested inside it,
and `path-remap-flags.sh` rejects a root listed after one nested inside it. With the nested cache
roots listed first, the cache-root map won and left the private source path and the build id in the
archive's debug strings, so two builds of the same sources produced different `libpython3.13.a`
bytes. The Wasm `make` also runs with the pinned `cpython.source_date_epoch`, which fixes `__DATE__`
and `__TIME__` in `getbuildinfo.o`. The pinned `Makefile.pre.in` producer keeps GNU make's physical
`VPATH` for source prerequisites and gives `Modules/getpath.o` a separate `PYTHON_GETPATH_VPATH`
variable, set to `/build/cpython-src` for Wasm builds. Native builds keep the physical default.
Configure and install output remain under the private cache; only compiler-visible metadata and
CPython's runtime prefix use logical paths. The normalizer accepts the generated one-assignment
`build_time_vars` module only, preserves key order and all value types, and fails when required
roots are absent, no path value changes, or a private host path remains. Root replacement observes
path boundaries, so a configured `/tmp/build` root cannot rewrite `/tmp/build-old`.

The stage then gets the same root replacement in its text metadata (`--text` mode for
`python3.13-config`, the installed `Makefile` and `config.c`, which must each change and keep their
mode), loses every `__pycache__` directory and the `bin/python3.13.js` launcher (whose bytes embed
the size of the build's `python313.zip`), and fails closed if any file still names the cache root,
SDK or `EM_CACHE`. A sysroot that already holds a CPython install is rejected, because the overlay
would otherwise keep stale files. The dependency pkg-config and CMake files still name the sysroot's
physical path, so `sysroot_tree_sha256` hashes the tree with that root replaced by `/assets` in file
contents and link targets (`tree_sha256(..., logical_root=...)` in `verify-dependencies.py`).

Run `bash web/runtime/python/build-cpython-paths-fixture-test.sh`,
`bash web/runtime/python/normalize-sysconfig-fixture-test.sh`, and
`bash web/runtime/python/path-remap-flags-fixture-test.sh` for focused schema, entrypoint dependency
paths and activation import, preservation, overlapping-root, path-with-spaces, no-op,
unknown-structure, prefix-sibling, unmapped-private-root (including `-I`/`-L` values), and quoting
checks. A fresh runtime build must still qualify the actual Wasm archive, `_sysconfigdata`, stdlib
imports, and Blender initialization.
