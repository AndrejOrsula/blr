# Quarantined and unsupported Blender reproductions

These probes use pure `bpy` without `blr` in the repository’s Docker image, running Blender 5.2.2 with `PYO3_PYTHON` from the top-level Dockerfile.

## Live-suite quarantine

The live suite excludes only `physics_fluid`. Its pure-`bpy` probe [`mantaflow_fluid_crash.py`](mantaflow_fluid_crash.py) backs [`physics_fluid.rs`](../../crates/blr/tests/physics_fluid.rs).
Blender 5.2 logs `'LevelsetGrid' object has no attribute 'setConst'`, then crashes at shutdown (exit 139).

```bash
"$PYO3_PYTHON" scripts/quarantine/mantaflow_fluid_crash.py
```

`EVALUATION_REACHED` prints before shutdown. Require exit 0 after shutdown. Remove quarantine only after the restored test and full live suite pass.

## Unsupported recursive raw document loading

Do not load a document recursively from a raw Blender `load_post` handler. Callback tracking cannot
prevent the native crash or recover the process. The image contains only the Mantaflow probe, so
mount this probe read-only into a locally built image. From the checkout root, mark caller binds and
local tags trusted through [`.docker/run.bash`](../../.docker/run.bash), and use the same image namespace for build and run:

```bash
DOCKERHUB_USER=andrejorsula .docker/build.bash latest
BLR_TRUSTED_LOCAL=true BLR_CONTAINER_INTERACTIVE=false .docker/run.bash \
  --trusted-local-confirm I_UNDERSTAND \
  -v "$PWD/scripts/quarantine/nested_document_load_crash.py:/tmp/nested_document_load_crash.py:ro" \
  latest bash -c '"$PYO3_PYTHON" /tmp/nested_document_load_crash.py'
```

Blender 5.2.2 prints `nested load entered` and `nested load returned`, then exits 139 before `outer load returned`. The root README’s
[document loading contract](../../README.md#runtime-and-errors) covers the safe facade boundary and recovery after non-crashing external loads.

## Unsupported replacement during library loading

Blender invokes `blend_import_post` inside `bpy.data.libraries.load(...).__exit__`. Reading the home file there frees the document being
finalized. The live suite keeps this case enabled. Of two batches of 300 fresh Blender 5.2.2
processes, 3 and 4 crashed (exit 139, once 134), some after `load returned`. Mount [`library_load_document_replace_crash.py`](library_load_document_replace_crash.py) read-only
as above, then repeat:

```bash
for i in $(seq 1 300); do "$PYO3_PYTHON" /tmp/library_load_document_replace_crash.py >/dev/null 2>&1; echo $?; done | sort | uniq -c
```

Live test `library_load_with_document_replaced_inside_exit_reports_stale_document` checks `blr`’s stale-document result and shares the native crash rate.
Host tests in `crates/blr/src/library.rs` check the result deterministically.
