# Unified shaderc and Tint dependency source build

Build the GLSL → SPIR-V → WGSL dependencies. Keep shaderc v2026.4 separate from Dawn/Tint
SPIRV-Tools; the combined archive linked but failed in Tint at runtime.

Transforms align Dawn/Tint and shaderc SPIRV-Tools, retain Tint's recovery point and limit Dawn
fetches to Abseil, SPIRV-Headers and SPIRV-Tools. Pins are in `pins.json`.

Use a new absolute dependency root and pinned Emscripten 7.0.1. `verify_sdk.py` checks the headless
revision/SDK; `acquire.sh` fetches six sources, applies transforms and records receipts. `build.sh`
accepts one to four jobs, isolates the SDK cache, verifies `em-config CACHE` and uses
`/usr/bin/python3` for CMake/SPIRV-Tools generators (logged in `logs/em-cache-selection.txt`).

Keep sources, builds, sysroot, receipts, logs and cache under that root. Failures retain owned partial
trees; retry with a new absent root. Scripts refuse existing outputs and do not clean.

```sh
DEPS=/absolute/path/to/new-private-shader-dependencies
EMSDK=/absolute/path/to/pinned-emsdk-7.0.1
web/runtime/gui/dependencies/acquire.sh --dependencies-root "$DEPS"
web/runtime/gui/dependencies/build.sh --dependencies-root "$DEPS" --emsdk "$EMSDK" --jobs 2
```

`patch-fixture-test.py` applies transforms to pristine sources and must print
`GUI_SHADER_PATCH_FIXTURES_OK exact_pins=2`. Offline `--self-test` in `web/check.mjs` rejects
unpinned revisions before copying.

```sh
web/runtime/gui/dependencies/patch-fixture-test.py \
  --dawn-source "$DEPS/tint/deps/src/dawn" \
  --shaderc-source "$DEPS/shaderc-unified/source/shaderc"
```

Build consumed Tint targets and separate shaderc/glslang archives; exclude Dawn's WebGPU port and
`shaderc_combined`. Keep ordered Abseil pins and flags `-pthread -msimd128 -fno-exceptions -fno-rtti`.
Tint maps the dependency root to `/blr-shader-dependencies` and keeps `-fexceptions` before
`-fno-exceptions`. Receipts bind flags and `build.sh`. The Wasm probe checks compiled WGSL entry point
and workgroup size.

Success records the ordered, hashed 63-archive closure in `archive-paths.txt` and
`archive-sha256.txt`. `shaderc-unified/receipt.json` and `tint/receipt.json` use relocatable
root-relative `path_base` and paths. Pass `--dependencies-root "$DEPS"` to the verifier to export
ordered library lists:

```sh
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group shaderc
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group tint
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group abseil
python3 web/runtime/gui/dependencies/export-archive-list.py --dependencies-root "$DEPS" --group spirv
```

The lists feed four ordered GUI library arguments with one Dawn-pinned SPIRV-Tools pair. Stack,
memory and Node probes check only this shader pipeline.

Historical v2024.4/Emscripten 6.x receipts apply only to their inputs. Current pins passed source/SDK
checks; a one-job build produced 63 verified archives and Node emitted WGSL. Dawn's `all` target fails
in its unrelated WebGPU port, so build consumed archives only. GUI/browser checks remain separate. See
[GUI inputs and qualification](../README.md#inputs-and-qualification) for the source boundary.
