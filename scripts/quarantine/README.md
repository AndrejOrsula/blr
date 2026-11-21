# Quarantined and unsupported Blender reproductions

These minimal probes use pure `bpy` with no `blr` code. Run them only inside the repository's Docker
`bpy` image, which uses Blender 5.2.2 and the configured `PYO3_PYTHON` from the top-level
`Dockerfile`.

## Live-suite quarantine

This table lists reproductions backing entries in [`scripts/live_quarantine.txt`](../live_quarantine.txt).
Only `physics_fluid` is excluded from the live suite.

| Reproduction | Quarantined binary | Expected on Blender 5.2 |
| --- | --- | --- |
| `mantaflow_fluid_crash.py` | `crates/blr/tests/physics_fluid.rs` | Pinned Blender 5.2.2 Mantaflow callback error (`'LevelsetGrid' object has no attribute 'setConst'`), followed by a process crash during normal shutdown (observed exit 139) |

Run inside the image:

```bash
"$PYO3_PYTHON" scripts/quarantine/mantaflow_fluid_crash.py
```

The `EVALUATION_REACHED` marker only means the script's dependency-graph calls returned; it prints before normal Python/Blender shutdown and is not a success signal. On the pinned Blender 5.2.2 runtime, the callback logs the missing `LevelsetGrid.setConst` error and normal shutdown currently exits nonzero (observed exit 139). A successful reproduction run requires a direct process exit of 0 after normal shutdown. Remove the quarantine entry and reproduction only after the restored `physics_fluid` live test and the full live suite pass.

## Unsupported recursive raw document loading

This probe documents a separate Blender crash boundary. It is not a live-suite quarantine entry
and has no quarantined test binary. Do not recursively load a document from a raw Blender
`load_post` handler: callback tracking in `blr` cannot prevent this native crash, and the runtime
cannot be recovered in the same process after a crash. Start a fresh process for further work.

The image copies only `mantaflow_fluid_crash.py` from this directory, so mount this probe
read-only into a locally built image. The caller bind and the local image tag are both
trusted-local capabilities of [`.docker/run.bash`](../../.docker/run.bash). Only its default
read-only `/etc/localtime` bind and a digest-qualified `IMAGE_NAME` need no confirmation, and the
wrapper checks only that digest's form, not that it names an approved registry manifest. Set one
image namespace for both commands: otherwise the build infers the logged-in Docker Hub user while
the run defaults to `andrejorsula`, and `latest` would then not name the image just built. From the
checkout root:

```bash
export DOCKERHUB_USER=andrejorsula
.docker/build.bash latest
BLR_TRUSTED_LOCAL=true BLR_CONTAINER_INTERACTIVE=false .docker/run.bash \
  --trusted-local-confirm I_UNDERSTAND \
  -v "$PWD/scripts/quarantine/nested_document_load_crash.py:/tmp/nested_document_load_crash.py:ro" \
  latest bash -c '"$PYO3_PYTHON" /tmp/nested_document_load_crash.py'
```

On Blender 5.2.2, expect `nested load entered` and `nested load returned`, then a nonzero process
exit (observed 139) before `outer load returned`. The nested return marker is not a success signal;
the outer operation does not return normally. See the root README's
[document loading contract](../../README.md#runtime) for the safe
facade boundary and attachment recovery after non-crashing external loads.

## Unsupported document replacement inside a library load

This probe documents a third Blender crash boundary. It is not a live-suite quarantine entry.
Blender runs `blend_import_post` handlers inside `bpy.data.libraries.load(...).__exit__`; a
handler that reads the home file there frees the document the load is still finishing. On Blender
5.2.2, two batches of 300 fresh-process runs crashed 3 and 4 times (exit 139, once 134; some after
`load returned`) and the rest exited 0. Mount it read-only as for the recursive-load probe and run it repeatedly:

```bash
for i in $(seq 1 300); do "$PYO3_PYTHON" /tmp/library_load_document_replace_crash.py >/dev/null 2>&1; echo $?; done | sort | uniq -c
```

The live test `library_load_with_document_replaced_inside_exit_reports_stale_document` enters
this boundary on purpose to pin `blr`'s stale-document result, so it inherits the same rate of
native crashes; host tests in `crates/blr/src/library.rs` pin that result deterministically.
