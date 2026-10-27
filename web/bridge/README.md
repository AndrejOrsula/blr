# Private bounded scene bridge

This crate extends the existing `_blr_browser_probe` built-in. It keeps
`run_cube_probe(size)` and adds `run_scene(json_text)`, a bounded demo interface over the real
`blr` hand layer. It does not expose the full native `blr` API.

`run_scene` remains the headless v1 preview path: it creates a temporary scene, returns owned
`blr-scene-v1` geometry, and removes the exact identities it created before returning. The GUI
consumer is a separate persistent lifecycle. Its Python calls must be dispatched by the selected
Blender UI fork onto Blender's Python owner thread; this crate does not define the JS/C queue or the
fork's event-loop API. The functions below have qualified browser dispatch and scene/edit/export
workflows in the recorded headless and physical-GPU artifacts. Qualification applies to those exact
inputs; changed bridge, driver or runtime inputs need their affected checks again.

The persistent built-in API is:

```python
create_gui_scene(commands_json) -> json_text
run_python_gui_scene(source) -> json_text
run_python_scene(source) -> json_text
snapshot_gui_scene(lease_token) -> json_text
reset_gui_scene(lease_token) -> json_text
invalidate_gui_scene() -> None
```

The built-in exports `GuiRuntimeUncertainError`, a `RuntimeError` subclass. GUI calls raise it
when cleanup, context restoration, lease-state access, or an earlier poisoned operation makes scene
state uncertain. Drivers should stop Rust bridge dispatch and clear the browser-side lease on this
exception. Keep the editor and user edits open until the user closes it; show any last validated
GLB only as stale fallback. Ordinary validation, active-lease, stale-token, and Edit Mode
reset-preflight errors remain regular `RuntimeError` values; Edit Mode rejection is safe to recover
from by leaving Edit Mode and retrying reset. The exception message preserves primary and cleanup
diagnostics when both operations fail.
The poison check precedes create input parsing, so every create request in an uncertain process
reports `GuiRuntimeUncertainError`, even when its JSON is malformed.

Python entrypoints execute real source in Blender's existing interpreter on its owner thread. The
fresh namespace exposes `bpy` and compiles as `playground.py` for useful tracebacks. Source is capped
at 256 KiB, newly created Blender IDs per call at 4,096, and each captured stdout, stderr, and
traceback field at 64 KiB. Headless Python returns the
fixed `blr-python-scene-v1` envelope with `ok`, `scene`, `lease_token`, `missing`, `stdout`,
`stderr`, and `traceback`. GUI Python returns `blr-python-scene-v2`, which adds `relinquished`, the
count of the replaced lease's datablocks preserved because other data still uses them; it is `0`
when no lease was replaced or the run failed. Recoverable source, execution, and capture failures
return `ok:false`, `scene:null`, and diagnostics; a GUI failure preserves the old token when one is
active. Headless
success has a null token and removes its exact newly created Blender IDs after snapshotting when
they have no remaining users. If Python attaches a new ID to pre-existing data, cleanup retains it,
reports its exact `bpy.data` collection and `session_uid`, and returns a cleanup error. Empty scenes
are valid.

Creation accepts the same `blr-scene-commands-v1` command and all existing object, geometry,
coordinate, and size bounds as `run_scene`. It creates typed `blr` primitives and returns
`{"schema":"blr-gui-scene-v2","relinquished":0,"lease_token":"gui-1","scene":{"schema":"blr-scene-v1","objects":[...]},"missing":[]}`,
where `relinquished` counts the replaced lease's preserved datablocks.
The token is process-local and opaque; Blender IDs are never returned. A new Rust or Python GUI run
stages and validates its generated meshes while the current lease remains available, then removes
only the old lease's exact owned IDs before publishing the new token. Failed Python staging removes
only IDs introduced by that attempt and preserves the prior lease. Rust staging cleanup is restricted
to its captured object and mesh identities. Uncertain retirement poisons the process. Rust-generated
objects are selected with the last one active. Python mesh objects are captured by exact new
`session_uid`, actual Blender name, and `object.color`, ordered by their creation identity; name
collisions retain Blender's actual assigned name in the snapshot. A newly created camera, light, or other non-mesh object makes capture
fail, and the attempt's new IDs are removed when unused. Other newly created datablocks, including
materials and collections, are tracked in the Python lease. Retirement removes leased objects
first, then removes owned datablocks one at a time only when `ID.users` is zero. Data still used by
another object or still linked elsewhere, such as a mesh shared with a user's Alt-D duplicate, is
preserved and its ownership is relinquished when the lease ends. That outcome is certain, so it
does not poison the process: replacement and reset report the number of distinct relinquished
Blender IDs as `relinquished`, and later scene calls keep working. Failed Python staging cleanup
still reports retained IDs as a cleanup error. The snapshot includes generated mesh objects only.

Snapshot takes the active lease token and returns the GUI envelope as
`blr-gui-scene-v1`, without `relinquished`, with current
`blr-scene-v1` world-space geometry for the leased generated objects in `.scene` and missing
original names in `missing`. It observes those objects' current names, `object.color`, meshes, and
transforms after Blender UI edits and does not alter selection. Separately created Blender objects
are neither adopted nor included in the snapshot.
Same-name objects are never adopted. Reset takes the lease token and returns
`{"schema":"blr-gui-reset-v2","lease_token":"gui-1","removed":1,"missing":0,"relinquished":0}`. It
removes only still-present leased object identities and owned datablocks when unused, and counts
preserved leased datablocks, including meshes of removed objects, in `relinquished`. Reset
rejects before mutation while Blender is in Edit
Mode; exit Edit Mode and retry. An uncertain cleanup poisons later scene calls in that Blender
process. Calls retain only scalar Blender IDs and plain metadata between owner-thread invocations;
no Python objects or `blr` handles cross calls.

The current `blr` original-mesh snapshot seam rejects Edit Mode. The bridge snapshot path
temporarily leaves Edit Mode and restores it around the owned snapshot; a failed mode restoration
is an uncertain lifecycle error. The Python driver must call `invalidate_gui_scene()` from its
persistent `bpy.app.handlers.load_pre` handler on the same thread that registered the built-in
before Python initialization. The bridge checks that thread before clearing only Rust lease
scalars and invalidating the token; it does not read or delete document IDs. `load_post` may then
resume owner-thread dispatch.

GUI scene operations are not reentrant. While a create, Python execution, snapshot, or reset is in
flight, nested bridge scene calls fail without waiting. `invalidate_gui_scene()` remains callable
from Blender's same-thread document-load handler: it clears the active lease and advances an epoch
without waiting for the operation in flight. If a document load occurs during Python execution,
that call returns a structured failure with no lease and does not publish a snapshot from the new
document as the attempted scene. The newly loaded document and any arbitrary Python mutations made
after the load remain outside bridge rollback and lease ownership. This prevents stale-token reuse
and same-thread deadlock; it does not make arbitrary Python document changes transactional.
Rust scene staging and lease retirement also check the epoch around Blender operations that can
invoke callbacks. If a load occurs during staging or cleanup, the bridge stops immediately and
does not inspect old-document IDs, restore old context references, or roll back against the new
document. Because an operator may have created an ID on either side of the load callback, Rust
staging reports an uncertain lifecycle error and poisons subsequent scene operations when it
cannot establish safe cleanup. A reset interrupted by a load stops without touching the new
document; the load handler has already invalidated the old lease.

Python is trusted code running inside Blender, not a sandbox. It can alter or delete pre-existing
objects, change settings, write files, import modules, and perform other side effects. The lease can
remove newly created objects after an error, but it cannot roll back arbitrary changes to baseline
data or other Python state. Python execution is synchronous on Blender's owner thread and cannot be
safely hard-interrupted after dispatch. Document-load behavior still requires live browser acceptance.

## Build boundary

This is a private companion crate and declares `publish = false`. Its explicit Cargo workspace
boundary keeps standalone commands and lockfile resolution separate from the repository workspace.
The `blr` dependency is a relative path to `../../crates/blr`, so the checkout can be moved without
rewriting a developer-specific path.

Native executable links opt into the Linux static-Python contract with
`BLR_SYS_EMBED_NOPIE=1`. The bridge emits `-no-pie` and `-Wl,--export-dynamic` for its own
executable targets so embedded Python extensions can resolve Python C-API symbols from the host
executable. Unset or `0` leaves normal builds unchanged; other values fail, and `1` is supported
only on Linux. These Cargo link arguments do not propagate through the bridge's `rlib` or
`staticlib`: standalone consumers that embed the static Python runtime own the same executable
link requirements. The Emscripten runtime build unsets this native-only setting.

Native development and Blender 5.2.2 qualification use Rust 1.92. The browser runtime uses a
separate `wasm32-unknown-emscripten` build with Rust `nightly-2026-10-21` and Emscripten SDK
6.0.13. That nightly toolchain is specific to the Emscripten runtime build; it does not change
the crate's native Rust version requirement. Run the browser build from the isolated runtime
recipe that supplies the matching PyO3 cross configuration,
Emscripten environment, and pthread/atomic flags.

Standalone native checks:

```sh
cargo fmt --manifest-path web/bridge/Cargo.toml -- --check
cargo clippy --manifest-path web/bridge/Cargo.toml --offline --locked --lib --example native -- -D warnings
cargo run --manifest-path web/bridge/Cargo.toml --offline --locked --example native
```

The native example requires Blender 5.2.2's matching embedded Python and reports only native
Blender evidence. A host-only compile does not qualify live Blender behavior or the Emscripten
binary.

Input is UTF-8 JSON no larger than 256 KiB:

```json
{"schema":"blr-scene-commands-v1","objects":[
  {"kind":"cube","name":"box","location":[0,0,0],"rotation":[0,0,0],
   "scale":[1,1,1],"color":[0.8,0.2,0.1,1],"size":1}
]}
```

Supported kinds: `cube`, `uv_sphere`, `cylinder`, `cone`, `torus`, and `plane`. Object names are
unique, nonempty UTF-8 strings up to 128 bytes. Transforms are finite and bounded to +/-1000;
scale components must be nonzero. Linear RGBA values are bounded to 0..=1. The bridge preflights a
rotation-independent sphere bound for each primitive using its local bounding radius, maximum
absolute scale component, and maximum absolute location component; it rejects before mutation if
that sum can exceed the +/-1,000,000 world-coordinate output limit. Primitive sizes are
positive and at most 1000, except cone `radius2`, which may be zero. Sphere segment/ring counts
are 3..=64, cylinder/cone segments 3..=128, and torus segment counts 3..=64. Defaults are
documented by the input structs and constructor mapping in `src/lib.rs`. Unknown or duplicate
fields, unused per-kind parameters, and invalid values fail before scene mutation. The entire batch
is limited to 64 objects, 100,000 vertices and 200,000 triangles. The smallest positive primitive
feature multiplied by the smallest absolute scale component must be at least 0.0001 Blender world
units. This avoids Blender operator clamping and transforms that collapse geometry at f32 precision.
The JSON structs remain the deserialization boundary; after the existing ordered checks pass,
defaults and constructor inputs are stored once as typed `MeshPrimitive` and `PrimitivePlacement`
values shared by validation and creation.

Output is a JSON string with schema `blr-scene-v1` and fields `objects[].name`,
`objects[].positions`, `objects[].triangles`, and `objects[].color`. Positions are actual owned
original-mesh snapshots in world coordinates (right-handed, Z-up). Triangle indices are the
Blender snapshot's native loop-triangle vertex indices and preserve winding; triangle-list order
is not semantic and may vary between snapshots. Coordinates must be finite and within
+/-1,000,000. `color` is linear RGBA preview tint metadata; no material datablock is made. No
normals or analytic substitute geometry are emitted. For a negative-determinant world transform,
triangle corner order is reversed to preserve outward winding after reflection.

Every successful recipe records baseline object, mesh, and material `session_uid` inventories,
tracks each new object and mesh by exact ID identity, deletes only those new IDs, and checks the
inventories are unchanged before returning. Private Python bridge inventories include every
concrete `bpy.data` collection, skipping the aggregate `bpy.data.all_ids` view so each ID is
recorded once, and propagate collection, iteration, `session_uid` access, and integer
conversion failures. An incomplete post-execution inventory stops cleanup before deletion;
uncertain cleanup poisons later scene calls in that Blender process. Snapshots reject zero-area
triangles and failed geometry/snapshot paths clean up
all previously created owned identities. Input errors do not mutate the scene. Panics are caught on unwind-capable native
builds; the browser target uses panic-abort, so the host must discard that worker after an abort.

`examples/native.rs` registers the built-in before PyO3 initializes Python, requires Blender
5.2.2, checks the unchanged cube probe, exercises all six primitives through headless and GUI
creation and repeated runs, validates actual returned indices/world coordinates, mirrored winding,
zero-tip cone counts, preflighted
world bounds, tiny-feature rejection, and cleanup, and checks that invalid inputs and successful calls
preserve object, mesh, and material inventories. Its Alt-D scenarios retire Python leases whose
mesh and material a duplicate still uses through replacement and reset, then check that the shared
data is preserved, `relinquished` is reported, and later GUI calls succeed.
