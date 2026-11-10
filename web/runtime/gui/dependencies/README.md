# Unified shaderc and Tint dependency source build

This private recipe builds the browser's GLSL → SPIR-V → WGSL dependency closure. It keeps shaderc
v2024.4 separate from Dawn/Tint's SPIRV-Tools archives. The older combined shaderc archive must
never be linked with Tint's closure: the mixed-version runtime probe linked but failed inside Tint
with a WebAssembly function-signature mismatch.

The maintained checked source transformations reproduce the observed adapter changes: Dawn builds
SPIRV-Tools in the same CMake context as Tint; Tint has the host-armed ICE recovery point used by
the paired Blender GPU source change; Dawn dependency acquisition fetches only Abseil,
SPIRV-Headers, and SPIRV-Tools; and shaderc imports Dawn's SPIRV-Tools static/opt pair while
building uncombined shaderc/glslang archives. Exact source and toolchain revisions live in
`pins.json`. Do not reuse either source tree, build tree, sysroot, cache, or receipt from the
investigation as a build output.

The scripts require a new absolute dependency root outside this checkout and an existing exact-pin
Emscripten 6.0.13 checkout. They do not install or mutate a global toolchain. Before building,
`verify_sdk.py` checks the exact headless Emscripten source revision, resolved SDK, activation file,
compiler tools, and distribution tree hashes without changing them. `acquire.sh` refuses an existing
root, fetches the six exact source revisions, applies the reviewed source transforms, checks the
three Dawn dependency commits, and writes a private acquisition receipt. `build.sh` accepts one to
four jobs. It sources the selected SDK first, resolves its cache, copies that cache to the new
dependency root, then sets `EM_CACHE` and asserts that `em-config CACHE` resolves there. No shared
SDK-cache write path is selected. CMake's FindPython takes the first versioned interpreter name on
`PATH`, so an unrelated Python 3.8 there once captured Dawn's generator and failed with
`module 'jinja2' has no attribute 'BaseLoader'`. `build.sh` therefore passes the system
`/usr/bin/python3` to both CMake configures and to the SPIRV-Tools grammar generator, and records
its version in `logs/em-cache-selection.txt`.

Keep dependency sources, CMake trees, sysroot, receipts, logs, probe, and cache in the external
root. A failed acquisition or build leaves its owned partial tree for diagnosis; use a new absent
root for another attempt. Scripts reject pre-existing build outputs and do not clean directories.

```sh
DEPS=/absolute/path/to/new-private-shader-dependencies
EMSDK=/absolute/path/to/pinned-emsdk-6.0.13
web/runtime/gui/dependencies/acquire.sh --dependencies-root "$DEPS"
web/runtime/gui/dependencies/build.sh --dependencies-root "$DEPS" --emsdk "$EMSDK" --jobs 2
```

`patch-fixture-test.py` replays the source transforms on pristine files read from the acquired
Dawn and shaderc checkouts after checking each `HEAD` against its `pins.json` revision, and prints
`GUI_SHADER_PATCH_FIXTURES_OK exact_pins=2` only on success; callers assert that line, not the
exit status. Its `--self-test` mode is offline and runs in `web/check.mjs`: it proves an unpinned
Dawn or shaderc `HEAD` is refused before any file is copied.

```sh
web/runtime/gui/dependencies/patch-fixture-test.py \
  --dawn-source "$DEPS/tint/deps/src/dawn" \
  --shaderc-source "$DEPS/shaderc-unified/source/shaderc"
```

The build uses Unix Makefiles because the recorded environment did not have Ninja. Shaderc builds
only its uncombined `shaderc` and `shaderc_util` targets, then stages those with glslang's `SPIRV`
and `glslang` archives; it does not run the install target that also emits `shaderc_combined`. The
nine Abseil archives are an explicit ordered list in `pins.json`, not every incidental archive
created by the broad Tint build. Tint and shaderc use `-pthread -msimd128 -fno-exceptions -fno-rtti`
as their effective Wasm ABI flags. Tint C and C++ compilation also maps the selected dependency root
to `/blr-shader-dependencies` with a shell-quoted `-ffile-prefix-map`, so roots containing spaces,
quotes, or backslashes stay one compiler option and assertion macros expanded from headers do not
retain the private SDK path in `__FILE__`. The Blender GUI consumer applies the same mapping to the
dependency root for its Tint headers. Each new Tint receipt binds the effective CMake C/C++ flags
and the producing `build.sh` digest, and its verifier checks the path map and ABI flags. Older
receipts remain historical evidence and must not be relabeled as remapped builds. Tint's CMake
command includes `-fexceptions` before the final `-fno-exceptions` to match the observed
configuration ordering. The semantic probe compiles a real GLSL compute source with shaderc, checks
the SPIR-V magic/word stream, feeds those words to Tint in the same Wasm module, and requires WGSL
`@compute` plus the exact workgroup size. It checks the linked Wasm and Node output, so a successful
no-source/no-op link cannot produce a passing receipt.

On success, `archive-paths.txt` and `archive-sha256.txt` record the ordered, hashed 63-archive
closure. `shaderc-unified/receipt.json` and `tint/receipt.json` use root-relative `path_base` plus
relative paths; they remain relocatable. Pass `--dependencies-root "$DEPS"` to the GUI archive
verifier and get each ordered absolute library list with:

```sh
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group shaderc
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group tint
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group abseil
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group spirv
```

These outputs match the GUI recipe's four semicolon-ordered library arguments. The entire list is
one linker rescan group and contains exactly one Dawn-pinned `libSPIRV-Tools.a` and
`libSPIRV-Tools-opt.a` pair. The 16 MiB main and 4 MiB pthread stacks, 512 MiB initial memory, 4 GiB
maximum, memory growth, and Node semantic probe are shader-pipeline evidence only.

A fresh maintained acquisition and dependency build passed with the exact pins and two jobs. The
Tint, Abseil, and SPIRV-Tools archives built from the Dawn source tree; shaderc and glslang built
from their pinned source revisions. The generated receipts attest all 63 ordered archives, and the
GUI archive verifier accepted those real receipts. The same Wasm module compiled GLSL to SPIR-V,
passed those words to Tint, and emitted the required WGSL compute entry point under Node. The pinned
Emscripten SDK passed its exact tree check after the build. This qualifies the maintained dependency
recipe and shader pipeline only. Blender GUI link/build, rendering, and browser GUI acceptance
remain open.
