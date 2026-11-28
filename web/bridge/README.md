# Bounded scene bridge

The PyO3 bridge adds bounded `run_scene(json_text)` and `run_cube_probe(size)` to
`_blr_browser_probe`. Transient calls return `blr-scene-v1` geometry and remove created IDs; GUI
calls use a persistent lease. It does not expose the full native API.

The pinned browser runtimes use Blender 5.2.2; the [runtime recipe](../runtime/README.md), which
holds the Emscripten pins, builds 5.3.0. Native bridge examples use Blender 5.3.0 and Rust 1.92.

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

The patched Blender GUI runtime ([build inputs](../runtime/gui/README.md#inputs-and-qualification))
dispatches on its Python owner thread and supplies event-loop and JS/C queue APIs.
`GuiRuntimeUncertainError` marks uncertain cleanup, context or lease state; drivers stop Rust
dispatch, clear the lease and leave the last validated GLB stale. Validation, active-lease,
stale-token and Edit Mode reset-preflight errors are recoverable `RuntimeError`s. Leave Edit Mode to
retry. Create calls check uncertainty before parsing and preserve both errors if cleanup also fails.

Trusted Python runs with `bpy` on Blender's owner thread in a fresh `playground.py` namespace.
Limits: 256 KiB source, 4,096 new IDs per call, and 64 KiB each for stdout, stderr and traceback.
Headless `blr-python-scene-v1` fields: `ok`, `scene`, `lease_token`, `missing`, `stdout`, `stderr`,
`traceback`. GUI `blr-python-scene-v2` adds `relinquished` IDs kept from a replaced lease (zero if
none was replaced or the run failed). Recoverable errors return `ok:false`, `scene:null` and
diagnostics; failed GUI runs keep the active token. Headless success returns a null token and removes
unused new IDs after snapshotting. If new data attaches to existing data, cleanup preserves it,
reports its `bpy.data` collection and `session_uid`, and returns an error. Empty scenes are valid.

Creation applies `run_scene` limits and returns `blr-gui-scene-v2`: `relinquished`, an opaque
process-local `lease_token`, nested `blr-scene-v1` geometry and `missing`. Blender IDs remain
internal to the running process.
The bridge validates staged meshes, retires old owned IDs and publishes the token. Failed Python
staging removes only that attempt's IDs and keeps the old lease. Rust cleanup uses captured
object/mesh identities; uncertain retirement poisons later calls. The last Rust-generated object
stays active.

Capture orders objects by creation identity and records `session_uid`, Blender name and `object.color`;
collisions use Blender's assigned name. New non-mesh IDs fail capture. Leases track other new data.
Cleanup removes objects, then owned data with zero `ID.users`; shared Alt-D meshes survive.
Replacement/reset report separate `relinquished` counts without poisoning later calls. Failed staging
cleanup reports retained IDs as an error; snapshots include generated meshes only.

Snapshot returns `blr-gui-scene-v1` with world-space `.scene` geometry and missing original names.
It omits `relinquished` and reads leased names, colors, meshes and transforms without changing
selection or adopting separate or same-name objects.
Reset returns `blr-gui-reset-v2` with `lease_token`, `removed`, `missing` and `relinquished`, then
removes present leased IDs and unused owned data. Edit Mode reset fails before mutation. Snapshot
leaves and restores Edit Mode around the `blr` original-mesh seam; failed restoration makes state
uncertain. Between calls the bridge keeps only scalar IDs and metadata, never Python objects or
`blr` handles.

Before Python starts, the driver registers `bpy.app.handlers.load_pre`, which calls
`invalidate_gui_scene()` to clear lease scalars but keep document IDs; `load_post` resumes dispatch.
GUI calls are non-reentrant, though invalidation can advance the epoch mid-call. A load during Python
returns failure without a lease or new-document snapshot. The new document and later Python changes
are outside rollback and ownership. Rust staging and retirement check the epoch around Blender
callbacks and stop on load before touching old IDs or context. Unsafe cleanup poisons later calls;
interrupted reset stops after invalidation.

Python is unsandboxed and can change/delete existing data, settings and Python state, write files or
import modules. Lease cleanup owns new IDs only; it cannot undo baseline changes or interrupt a
dispatched call.

## Build and native checks

The companion's Cargo workspace depends on `blr` at `../../crates/blr`. On Linux,
`BLR_SYS_EMBED_NOPIE=1` adds `-no-pie` and `-Wl,--export-dynamic` for embedded Python symbols;
unset or `0` keeps default linking, and other values fail. The value `1` works only on Linux.
Because `rlib` and `staticlib` omit these flags, embedding executables set them. Emscripten unsets it.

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

Calls record baseline object, mesh and material `session_uid`s, then remove only new IDs and verify
the baseline. Python scans concrete `bpy.data` collections, not aggregate `all_ids`; collection,
iteration, UID and conversion errors propagate. An incomplete inventory stops cleanup before
deletion. Uncertain cleanup poisons later calls. Zero-area, snapshot and geometry failures clean
owned IDs; input errors do not mutate Blender. Native panics are caught when unwinding is enabled;
browser panic-abort requires discarding the worker.

`examples/native.rs` registers the built-in before Python startup and tests the cube and six
primitives in headless and GUI modes, including geometry, winding, bounds, cleanup, inventory and
Alt-D replacement/reset with shared data and `relinquished` counts.
