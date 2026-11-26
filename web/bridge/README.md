# Private bounded scene bridge

This private PyO3 companion extends `_blr_browser_probe`: it keeps `run_cube_probe(size)` and adds
`run_scene(json_text)`, a bounded `blr` hand-layer call. The transient `run_scene` call returns owned `blr-scene-v1` geometry and removes its exact created IDs.
The bridge exposes this bounded interface, not the full native API. The browser editor uses a separate
persistent lease.

Browser artifacts use Blender 5.2.2. Native development and parity use Blender 5.3.0 with Rust 1.92.
The Emscripten build uses the nightly and SDK pinned in the [runtime recipe](../runtime/README.md).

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

The selected Blender UI fork must dispatch calls on its Python owner thread and owns its event-loop
and JS/C queue API. This crate exports `GuiRuntimeUncertainError`, a `RuntimeError` subclass for uncertain cleanup, context
restoration or lease state. Drivers stop Rust dispatch and clear the lease on this error. The editor
remains open with the last validated GLB as stale fallback. Validation, active-lease, stale-token and
Edit Mode reset-preflight errors remain recoverable `RuntimeError`s. Leave Edit Mode and retry. Uncertainty is checked before create-input parsing, and combined failures retain primary and cleanup diagnostics.

Python entrypoints run trusted source in Blender's owner thread and a fresh `playground.py` namespace
with `bpy`. Source is capped at 256 KiB, each call at 4,096 Blender IDs, and stdout, stderr and
traceback at 64 KiB each. Headless results use `blr-python-scene-v1` with `ok`, `scene`, `lease_token`,
`missing`, `stdout`, `stderr` and `traceback`. GUI results use `blr-python-scene-v2`, adding
`relinquished` for IDs preserved from a replaced lease (`0` if none was replaced or the run failed).
Recoverable failures return `ok:false`, `scene:null` and diagnostics. Failed GUI runs keep the active
token. Headless success returns a null token and removes exact new IDs after snapshotting when unused.
If new data attaches to existing data, cleanup retains it, reports its `bpy.data` collection and
`session_uid`, and returns a cleanup error. Empty scenes are valid.

Creation uses the `blr-scene-commands-v1` limits accepted by `run_scene`, creates typed `blr`
primitives and returns
`blr-gui-scene-v2` with `relinquished`, an opaque process-local `lease_token`, nested `blr-scene-v1`
geometry and `missing`. Blender IDs stay private. Runs validate staged meshes before retiring only
old owned IDs and publishing a token. Failed Python staging removes only that attempt's IDs and keeps
the old lease. Rust cleanup uses captured object/mesh identities. Uncertain retirement poisons the
process. Rust-generated objects leave the last one active.

Python capture orders new objects by creation identity and records exact `session_uid`, Blender name
and `object.color`. Collisions use Blender's assigned name. New cameras, lights or other non-mesh IDs
fail capture, and unused attempt IDs are removed. Leases track other new datablocks. Retirement removes
objects first, then owned data with `ID.users` zero. Data still shared (such as an Alt-D mesh) survives
and ownership is relinquished without poisoning the process. Replacement/reset report its distinct ID
count as `relinquished`. Failed staging cleanup reports retained IDs as an error. Snapshots include
only generated meshes.

Snapshot takes the active token and returns `blr-gui-scene-v1` without `relinquished`, with current
world-space geometry in `.scene` and missing original names in `missing`. It reads leased names, colors,
meshes and transforms after edits without changing selection or adopting separate/same-name objects.
Reset returns `blr-gui-reset-v2` with `lease_token`, `removed`, `missing` and `relinquished`. It removes
present leased identities and unused owned data. Edit Mode reset fails before mutation. Snapshots leave
and restore Edit Mode around the `blr` original-mesh seam. Failed restoration makes lifecycle state
uncertain. Between calls, the bridge keeps only scalar IDs and plain metadata, never Python objects or
`blr` handles.

Before Python initialization, the driver registers persistent `bpy.app.handlers.load_pre` on the built-in
registration thread. It calls `invalidate_gui_scene()` to clear lease scalars without deleting document
IDs. `load_post` may then resume dispatch. GUI calls are non-reentrant and fail immediately.
Invalidation remains callable during a call, clears the lease and advances an epoch without waiting.
A load during Python returns structured failure, no lease and no snapshot from the new document. The
new document and arbitrary post-load Python mutations are outside rollback and ownership. Rust staging
and retirement check the epoch around callback-capable Blender operations and stop on load without
touching old IDs or context. Unsafe cleanup poisons later scene calls. A load-interrupted reset stops
without touching the new document because the handler already invalidated the lease.

Python is not sandboxed and can alter or delete existing data, settings and Python state, write files,
import modules or cause other side effects. Lease cleanup owns only newly created IDs. It cannot roll
back baseline changes. Calls are synchronous and cannot be hard-interrupted after dispatch. Document
load still needs live browser acceptance.

## Build and native checks

The companion crate sets `publish = false`, has its own Cargo workspace and depends on `blr` at
`../../crates/blr`. Native executable links may set `BLR_SYS_EMBED_NOPIE=1` for Linux `-no-pie` and
`-Wl,--export-dynamic` flags required by embedded Python C-API symbols. Unset or `0` keeps default
linking. Other values fail, and `1` works only on Linux. `rlib` and `staticlib` do not propagate these
flags, so embedding consumers set executable link options. The Emscripten recipe unsets this setting.

Standalone native checks:

```sh
cargo fmt --manifest-path web/bridge/Cargo.toml -- --check
cargo clippy --manifest-path web/bridge/Cargo.toml --offline --locked --lib --example native -- -D warnings
cargo run --manifest-path web/bridge/Cargo.toml --offline --locked --example native
```

The native example requires Blender 5.3.0 with matching embedded Python. It checks native behavior.
Host compilation does not test live Blender or the Emscripten binary.

## Command and geometry contract

Input is UTF-8 JSON, at most 256 KiB:

```json
{"schema":"blr-scene-commands-v1","objects":[
  {"kind":"cube","name":"box","location":[0,0,0],"rotation":[0,0,0],
   "scale":[1,1,1],"color":[0.8,0.2,0.1,1],"size":1}
]}
```

Kinds: `cube`, `uv_sphere`, `cylinder`, `cone`, `torus`, `plane`. Names are unique, nonempty UTF-8
and at most 128 bytes. Transforms are finite and within +/-1000. Scales are nonzero. Linear RGBA is
0..=1. A rotation-independent sphere-bound preflight rejects any primitive that could exceed the
output coordinate range of +/-1,000,000. Sizes are positive and at most 1000, except cone
`radius2`, which may be zero. Sphere segment/ring counts and torus segment counts are 3..=64.
Cylinder/cone segments are 3..=128. Defaults live in `src/lib.rs`. Unknown or duplicate fields,
unused kind parameters and invalid values fail before mutation. Batches allow at most 64 objects,
100,000 vertices and 200,000 triangles. The smallest positive primitive feature times the smallest
absolute scale must be at least 0.0001 Blender units, avoiding operator clamping and f32 collapse.
Validation resolves defaults to typed `MeshPrimitive` and `PrimitivePlacement` values shared by
validation and creation.

Output schema `blr-scene-v1` has `objects[].name`, `.positions`, `.triangles` and `.color`.
Positions are actual owned original-mesh snapshots in right-handed, Z-up world coordinates.
Coordinates must be finite and within +/-1,000,000. Triangles use Blender loop-triangle vertex
indices and preserve winding, though list order is not semantic. Negative-determinant transforms
reverse triangle corners to preserve outward winding. `color` is linear RGBA preview tint. No
material is created. No normals or analytic substitute geometry are emitted.

Successful recipes inventory baseline object, mesh and material `session_uid`s, track new object
and mesh identities, remove only those identities and verify unchanged baselines. Python inventory
covers concrete `bpy.data` collections (not aggregate `all_ids`) and propagates collection,
iteration, UID-access and conversion failures. An incomplete post-run inventory stops cleanup
before deletion. Uncertain cleanup poisons later calls. Zero-area triangles and snapshot/geometry
failures clean up owned IDs. Input errors do not mutate Blender. Native panics are caught when
unwinding is enabled. Browser panic-abort requires discarding the worker.

`examples/native.rs` registers the built-in before Python initialization and exercises the cube
probe, all six primitives through headless and GUI creation, geometry, reflected winding, cone
counts, bounds, cleanup and inventory preservation. Alt-D replacement/reset cases check shared
mesh/material survival, `relinquished` counts and continued GUI calls.
