# Private bounded scene bridge

This private PyO3 companion adds bounded `run_scene(json_text)` to `_blr_browser_probe`, alongside
`run_cube_probe(size)`. Transient calls return owned `blr-scene-v1` geometry and remove exact created
IDs. It exposes only this bounded interface, not the full native API. The browser editor uses a
separate persistent lease.

Browser artifacts use Blender 5.2.2. Native development and parity use Blender 5.3.0 with Rust 1.92.
The Emscripten nightly and SDK are pinned in the [runtime recipe](../runtime/README.md).

## GUI and Python calls

The persistent built-in exports:

```python
create_gui_scene(commands_json) -> json_text
run_python_gui_scene(source) -> json_text
run_python_scene(source) -> json_text
snapshot_gui_scene(lease_token) -> json_text
reset_gui_scene(lease_token) -> json_text
invalidate_gui_scene() -> None
```

The selected Blender UI fork dispatches on its Python owner thread and supplies event-loop and JS/C
queue APIs. `GuiRuntimeUncertainError` marks uncertain cleanup, context restoration or lease state.
Drivers stop Rust dispatch and clear the lease, leaving the editor open on the last validated stale
GLB. Validation, active-lease, stale-token and Edit Mode reset-preflight errors are recoverable
`RuntimeError`s. Leave Edit Mode to retry. The bridge checks uncertainty before parsing create input
and retains primary and cleanup diagnostics for combined failures.

Python runs trusted source on Blender's owner thread in a fresh `playground.py` namespace with `bpy`.
Limits are 256 KiB source, 4,096 new IDs per call and 64 KiB each for stdout, stderr and traceback.
Headless results use `blr-python-scene-v1` fields `ok`, `scene`, `lease_token`, `missing`, `stdout`,
`stderr` and `traceback`. GUI results use `blr-python-scene-v2` and add `relinquished` for IDs kept
from a replaced lease (`0` when none was replaced or the run failed). Recoverable errors return
`ok:false`, `scene:null` and diagnostics. Failed GUI runs keep the active token. Headless success
returns a null token and removes unused new IDs after snapshotting. If new data attaches to existing
data, cleanup preserves it, reports its `bpy.data` collection and `session_uid`, and returns an error.
Empty scenes are valid.

Creation uses the `blr-scene-commands-v1` limits accepted by `run_scene`, creates typed `blr`
primitives and returns
`blr-gui-scene-v2` with `relinquished`, an opaque process-local `lease_token`, nested `blr-scene-v1`
geometry and `missing`. Blender IDs stay private. Runs validate staged meshes before retiring only
old owned IDs and publishing a token. Failed Python staging removes only that attempt's IDs and keeps
the old lease. Rust cleanup uses captured object/mesh identities. Uncertain retirement poisons the
process. Rust-generated objects leave the last one active.

Python capture orders new objects by creation identity and records `session_uid`, Blender name and
`object.color`. Collisions use Blender's assigned name. New cameras, lights and other non-mesh IDs fail
capture. Unused attempt IDs are removed. Leases track other new datablocks. Retirement removes objects
first, then owned data with zero `ID.users`. Shared data such as Alt-D meshes survives. Ownership is
relinquished without poisoning the process. Replacement/reset report distinct `relinquished` ID
counts. Failed staging cleanup reports retained IDs as an error. Snapshots include generated meshes
only.

Snapshot returns `blr-gui-scene-v1` with world-space `.scene` geometry and missing original names.
It omits `relinquished` and reads leased names, colors, meshes and transforms without changing
selection or adopting separate or same-name objects. Reset returns `blr-gui-reset-v2` with
`lease_token`, `removed`, `missing` and `relinquished`. It removes present leased IDs and unused owned
data. Edit Mode reset fails before mutation. Snapshot leaves and restores Edit Mode around the `blr`
original-mesh seam. Failed restoration makes lifecycle state uncertain. Between calls the bridge keeps
scalar IDs and plain metadata only, never Python objects or `blr` handles.

Before Python initializes, the driver registers persistent `bpy.app.handlers.load_pre` on the
built-in registration thread. It calls `invalidate_gui_scene()` to clear lease scalars while keeping
document IDs. `load_post` can resume dispatch. GUI calls are non-reentrant. Invalidation may run during
a call and advance the epoch without waiting. A load during Python returns failure with no lease or
new-document snapshot. The new document and later Python mutations are outside rollback and ownership.
Rust staging and retirement check the epoch around callback-capable Blender operations. On load they
stop without touching old IDs or context. Unsafe cleanup poisons later calls. A load-interrupted reset
stops after the handler invalidates the lease.

Python is unsandboxed and can change or delete existing data, settings or Python state, write files,
import modules and cause side effects. Lease cleanup owns new IDs only and cannot roll back baseline
changes. Calls are synchronous and cannot be hard-interrupted after dispatch. Document load still
needs live browser acceptance.

## Build and native checks

The unpublished companion has its own Cargo workspace and depends on `blr` at `../../crates/blr`.
On Linux, `BLR_SYS_EMBED_NOPIE=1` adds `-no-pie` and `-Wl,--export-dynamic` for embedded Python C-API
symbols. Unset or `0` keeps default linking. Other values fail, and `1` works only on Linux. `rlib`
and `staticlib` do not carry these flags, so embedding executables set them. Emscripten unsets this
setting.

Standalone native checks:

```sh
cargo fmt --manifest-path web/bridge/Cargo.toml -- --check
cargo clippy --manifest-path web/bridge/Cargo.toml --offline --locked --lib --example native -- -D warnings
cargo run --manifest-path web/bridge/Cargo.toml --offline --locked --example native
```

The native example requires Blender 5.3.0 and matching embedded Python. Host compilation does not
test live Blender or the Emscripten binary.

## Command and geometry contract

Input is UTF-8 JSON, at most 256 KiB:

```json
{"schema":"blr-scene-commands-v1","objects":[
  {"kind":"cube","name":"box","location":[0,0,0],"rotation":[0,0,0],
   "scale":[1,1,1],"color":[0.8,0.2,0.1,1],"size":1}
]}
```

Kinds are `cube`, `uv_sphere`, `cylinder`, `cone`, `torus` and `plane`. Names are unique, nonempty
UTF-8 and at most 128 bytes. Transforms are finite within +/-1000, scales are nonzero, and linear RGBA
is 0..=1. Rotation-independent sphere bounds reject output beyond +/-1,000,000 coordinates. Sizes are
positive and at most 1000, except cone `radius2` may be zero. Sphere segments/rings and torus segments
are 3..=64. Cylinder/cone segments are 3..=128. Defaults are in `src/lib.rs`. Unknown or duplicate
fields, unused kind parameters and invalid values fail before mutation. Batches allow 64 objects,
100,000 vertices and 200,000 triangles. Minimum positive feature × minimum absolute scale must be at
least 0.0001 Blender units to prevent operator clamping and f32 collapse. Validation resolves defaults
to shared `MeshPrimitive` and `PrimitivePlacement` values for validation and creation.

`blr-scene-v1` contains `objects[].name`, `.positions`, `.triangles` and `.color`. Positions are
owned original-mesh snapshots in right-handed, Z-up world coordinates, finite within +/-1,000,000.
Triangles use Blender loop-triangle indices and preserve winding. List order has no meaning. Negative
determinants reverse corners to preserve outward winding. Color is linear RGBA preview tint. No
material, normals or analytic substitute geometry are emitted.

Successful calls inventory baseline object, mesh and material `session_uid`s, track new identities,
remove only those IDs and verify the baseline. Python scans concrete `bpy.data` collections and omits
aggregate `all_ids`. It propagates collection, iteration, UID-access and conversion failures. An
incomplete post-run inventory stops cleanup before deletion. Uncertain cleanup poisons later calls.
Zero-area triangles and snapshot/geometry failures clean owned IDs. Input errors do not mutate Blender.
Native panics are caught when unwinding is enabled. Browser panic-abort requires discarding the worker.

`examples/native.rs` registers the built-in before Python initialization. It tests the cube probe,
all six primitives in headless and GUI modes, geometry, reflected winding, cone counts, bounds,
cleanup and inventory preservation. Alt-D replacement/reset tests shared mesh/material survival,
`relinquished` counts and continued GUI calls.
