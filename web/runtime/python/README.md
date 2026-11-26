# CPython path privacy

`build-cpython.sh` cross-builds CPython for `/assets`, installs into a fresh private `DESTDIR`,
normalizes metadata and overlays it into the owned sysroot without host paths.

The build uses CPython 3.13.18 from
`https://www.python.org/ftp/python/3.13.18/Python-3.13.18.tar.xz`, SHA-256
`abb0102e6d4ae027509bcb82327d9dd85515b44a3ba8ad538cfc5e9847029f68`. Pinned
`source_date_epoch` `1792953083` is the archive's maximum member timestamp.

The compiler maps roots to `/build/...`, `/toolchain/emsdk` and `/toolchain/em-cache`.
`path-remap-flags.sh` enforces parent-before-nested order. Wasm `make` uses pinned
`source_date_epoch`. Patched `Makefile.pre.in` preserves physical prerequisites while mapping
`Modules/getpath.o`. Native builds keep the default.

The normalizer accepts only generated one-assignment `build_time_vars`, preserving key order/types.
It requires every expected root, a replacement and no private paths. Replacements respect path
boundaries. Configure/install outputs stay private.

Staged `python3.13-config`, `Makefile` and `config.c` are normalized without mode changes. Staging
drops `__pycache__` and `bin/python3.13.js`, rejects cache/SDK paths and refuses existing installs.
Tree digests map the sysroot to `/assets`. Pkg-config/CMake retain it.

Run `bash web/runtime/python/build-cpython-paths-fixture-test.sh`,
`bash web/runtime/python/normalize-sysconfig-fixture-test.sh` and
`bash web/runtime/python/path-remap-flags-fixture-test.sh` for path/schema, preservation, no-op and
quoting checks. Runtime checks cover the Wasm archive, `_sysconfigdata`, standard-library imports and
Blender startup.
