# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## blr \[0.2.0\] - unreleased

### Changed

- Both workspace crates use Rust edition 2024 and Cargo resolver 3. The minimum Rust
  version remains 1.92, and the Blender target remains 5.2.0.

Performance timings below are historical September 3 diagnostic measurements from a dirty
worktree, not release benchmarks.

- Both crates target crates.io and the public `AndrejOrsula/blr` repository, with GitHub Pages API
  documentation.
- The Docker run wrapper accepts `BLR_CONTAINER_INTERACTIVE=false` for automation without
  stdin/TTY allocation. Interactive defaults and trusted-local access checks are preserved.
- Blender executable-path assignment and `bpy.utils.execfile` pass UTF-8 Python strings;
  `execfile` passes its module through Blender's keyword-only `mod` argument. Non-UTF-8 paths
  fail before Python assignment or execution. `blend_paths` documentation now describes external
  file references, which can include relative paths.
- `keyframe_transform` documentation now states its existing Euler-only channel policy.
  Quaternion and axis-angle animation use explicit `rotation_quaternion` and
  `rotation_axis_angle` keyframe insertion. Rigid-body role documentation now explains that a
  newly created shared world remains when later role setup fails with `PartialMutation`.
- `TempOverride` now enforces owner-thread LIFO cleanup. Out-of-order explicit close rejects
  without consuming the guard; out-of-order Drop defers cleanup until inner guards close.
  Uncertain entry or exit terminally invalidates the runtime before releasing Python managers.
  Safe document replacement requires all overrides closed; external replacement with a live
  override requires a fresh process.
- Safe project loads reject nested or extra document callbacks instead of attributing an inner
  raw load to the outer project's document epoch. Once the outer operation and raw callbacks
  have settled, `BlendProject::attach_current` remains the explicit recovery path.
  Recursive raw Blender loads from load handlers remain unsupported: Blender 5.2 can crash
  before returning, as reproduced independently of blr.
- Operator execution distinguishes proven preflight failures from invocation and post-dispatch
  uncertainty while preserving source errors and the public executor signature. Private adapter
  markers carry phase information; unclassified custom-adapter failures remain conservative.
- Material creation registers exact-resource rollback before typed extraction or node setup.
  Scene world/compositor removal and observation-pass restoration verify their postconditions;
  resolution, frame-range and compositor assignments retain primary and cleanup diagnostics.
  Frame ranges reject descending bounds and verify the final coupled pair. Render filepath
  readback rejects truncation before dispatch. Failed rendering reports possible partial mutation
  and never deletes external output files.
- Direct object constructors register raw-resource cleanup before extraction, and synchronize the
  view layer before returning linked objects. Constructor mutations invalidate evaluated-mesh
  reservations on both success and failure. Dynamic operator invocation invalidates reservations
  before entering Python, after callable lookup and argument preflight.
- Bulk `foreach_set` writes now hand Blender a native `array.array` built from the values'
  machine bytes instead of a Python list holding one float object per value. Image pixel writes,
  shape-key positions, and float/vector/colour/UV attribute writes all share the helper; the data
  written is identical. Measured 2026-09-03: a 2,048 x 2,048 RGBA float image write fell from
  421 ms to 66 ms, and smaller writes improved by up to 21x.
- Receiver-context restoration now indexes the view layer by `session_uid` once per call instead of
  re-iterating the whole layer for each saved selection token. Behavior is unchanged — tombstones
  are still skipped, the not-a-member error text is the same, selection writes keep their order,
  and the exact whole-set readback still runs — but restoring a fully selected 1,024-object layer
  fell from 707 ms to 10.9 ms.
- Bulk `foreach_get` read-back now allocates its `array.array` from a zeroed byte buffer and reads
  it back with `tobytes` instead of building a Python list of N numbers and extracting element by
  element. `array.array` stores machine-native values, so the returned data is identical; only the
  plumbing changed. Every bulk read inherits it — vertex positions and normals, triangle indices,
  image pixels, and every mesh-attribute readback. The 2026-09-03 measurement recorded
  4.7x-5.4x faster position reads, 131 ms to 27 ms for 1,048,576 vertices.
- Library link/append name validation now builds one membership set per call instead of scanning
  the available-name list once per requested name. Behavior is unchanged — requested order,
  duplicates, missing-name occurrence order, the available-list diagnostic order, and the exact
  error string are all preserved — but the check no longer costs `O(requested x available)`. The
  authorized 2026-09-03 baseline measured 29.7 ms for 4,096 requested names against 4,096 available
  and 73 us for the replacement.
- Library link/append failures after `data_to` assignment now treat Blender's `__exit__` and
  post-exit typed extraction as mutation-boundary errors. The loader removes only datablocks proved
  new by a complete `bpy.data` RNA-identity delta; unknown ownership or failed cleanup returns
  structural `BlError::PartialMutation` while retaining primary and cleanup diagnostics, and every
  entered context still closes exactly once.
- Shader texture helpers now pass Blender 5.2's `check_existing=false` on every image load. A call
  removes only an image proven new by its exact returned RNA identity or a unique before/after
  pointer delta; pre-existing, shared, and ambiguous datablocks are never removed. Roughness and
  normal-map helpers reject a pre-existing/shared image before assigning `Non-Color`; uncertain
  mutation or ownership-proof failures report `PartialMutation`, and primary plus cleanup failures
  remain paired with residual state preserved.
- **Breaking:** `MeshExt::from_data` now borrows its existing mesh receiver (`&self`), clears and
  replaces its geometry before calling Blender's append-oriented `from_pydata`, and never deletes
  or replaces that caller-owned data-block. Knowable structural, index, finite-Blender-`f32`,
  repeated-face-index, non-editable-ID, linked-data-block, library-override, shape-key, and
  mesh-animation errors are rejected before mutation. Clearing also removes geometry-derived state
  such as UV layers, attributes, and vertex-group weights; failures after the clear begins,
  including populate, validation, and repair reports, return structural
  `BlError::PartialMutation` evidence.
- Saving preserves an existing case-insensitive `.blend` extension (including `.BLEND`). A lone
  filename exactly `.blend` (case-insensitively) is also preserved, even though Rust reports no
  extension; other extensionless paths receive lowercase `.blend`. A trailing dot is an explicitly
  present empty extension and is rejected. The crate root re-exports `semver` so callers can name
  the `Version` returned by `blr::bpy_version` as `blr::semver::Version`.
- **Breaking:** generated `PyCollection::get` now converts only Python
  `IndexError` to `None` (was `IndexError`/`KeyError`) and `get_by_key` only `KeyError` (was
  `KeyError`/`IndexError`/`TypeError`); other Python errors propagate instead of being
  swallowed. Regenerated from pinned `pyo3_bindgen`
  `e199ed593b576eea754d9ea087f7baf915bd570b`.
- Regeneration is now provenance-pinned: `crates/blr_sys/generated/provenance.json` records the
  schema/provider hashes, exact generator revision, PyO3 version, flags, and output identity; the
  drift gate fails closed on a missing/stale manifest, a wrong-revision or dirty generator
  checkout, or an unacknowledged `PYO3_BINDGEN_BIN` override, and the provider emits the
  versioned external-IR envelope (`schema_version` 1).
- Tracing field/event names are now a tested contract; observable renames for subscribers:
  temp-override span `phase` → `operation`, thread fields `owner`/`current` →
  `owner_thread`/`current_thread`, cleanup-only warning field `error` → `cleanup_error`,
  path-valued fields replaced by redacted `file_name` (final component only), and the
  geometry-returning bmesh completion message is now `"bmesh operator returned geometry"`. New
  debug/info session-lifecycle and structured rollback diagnostic events were added; the library
  still installs no subscriber.
- **Breaking:** safe hand-layer Blender access now requires an explicit process-lifetime
  `BlenderSession`/owner-checked `SessionAccess`; safe APIs no longer accept an unconstrained
  `Python` token, and `BlendProject::Default` was removed.
- `BlenderSession` instances now share process-wide runtime liveness and document generations;
  persistent Blender load handlers invalidate old `BlendProject` epochs before replacement.
  Pre-dispatch path, encoding, argument, and poll failures preserve the current ready document;
  failures after dispatch or an ambiguous callback boundary remain document-invalidated until
  explicit reattachment.
- Import/export builder facades are fallible and dynamic operators return validated
  `OperatorOutcome` values. Only Blender's `{FINISHED}` status is normal success.
- **Breaking:** `OperatorExecutor::execute` now returns the PyO3-free `OperatorResult`; typed
  `OperatorExecutionError` values preserve adapter versus outcome failures, while import/export
  facades still convert them ergonomically to `BlError`.
- **Breaking for custom format implementers:** `BlendImport`/`BlendExport` now require typed
  `operator() -> BlResult<OperatorId>` and wire-neutral `operator_arguments()` methods. Replace
  the 0.1 operator tuple and direct `to_kwargs` implementation; `to_kwargs_raw` is the provided
  PyO3 compatibility bridge. Built-in and custom recording-adapter tests pin the new contract.
- Defined facade tiers: named hand-written modules are the stable tier, root/prelude reexports are
  convenience compatibility paths, and `raw::{blr_sys, pyo3, bpy}` is the explicit escape hatch.
  Existing root `blr_sys`/`pyo3` paths remain available. The `python` Cargo feature remains an
  accepted no-op compatibility marker because Blender/Python support is unconditional.
- Extension-based format discovery now rejects DAE/COLLADA and X3D immediately; their explicit
  legacy types and enum variants remain source-compatible but return unsupported errors because
  Blender 5.2 has no corresponding operators.
- **Complete reshape to codegen-backed bindings.** `blr` is now a hand-written idiomatic
  layer over `blr_sys`, a generated raw-binding crate emitted from a pinned Blender RNA
  schema via `pyo3_bindgen`. This replaces the previous hand-curated single crate.
- Target Blender **5.2 LTS** (was 3.6/4.x); runtime is Blender's bundled CPython 3.13.
- Upgraded to **pyo3 0.29** (was 0.20); MSRV **1.92**.
- `0.2.0` is a full break from the hand-written `0.1.0`; APIs are not source-compatible.
- Pinned RNA schema re-dumped from the **final Blender 5.2.0 LTS release** (tag `v5.2.0`;
  was 5.2.0 LTS Beta); `blr_sys` bindings regenerated. Live suite validated against a
  from-source final `bpy`.
- **Breaking:** nullable RNA pointer properties now lower to `Option<T>` in the generated
  bindings — getters return `Ok(None)` where Python holds `None` (previously an extraction
  error), and writable ones take `Option<T>` setter arguments (`None` unassigns). Pointers
  RNA marks `is_never_none` (e.g. `Scene.render`) keep the bare `T`. Correspondingly, the
  tier-1 `bpy::context` accessors (`scene`, `view_layer`, `window`, `screen`, ...) now
  return `Result<Option<T>>`, matching the tier-2 `context_manifest` accessors.
- Generated bindings track the post-0.6 `pyo3_bindgen` generator: shared wrapper
  boilerplate moved from per-class inherent methods to `#[inline]` default methods —
  `bind`/`as_any` on the generated `PyObjectBase` root trait, `clone_ref` on its
  `PyTypeMarker` subtrait (both re-exported by `blr::prelude`; code importing the prelude
  is unaffected) — and blr's RNA IR now declares
  enum lowering per enum (`string_backed`, `plain_mirror` fields) instead of the
  document-wide `--enum-string-backed`/`--lenient-ir` flags.
- Element-typed RNA collection properties bind as the typed read surface
  `PyCollection<Element>` (`len`/`get`/`iter`), re-exported by the prelude; hand-layer
  internals adopted it (public signatures unchanged).
- Release verification separates secretless PR validation from trusted drift/release jobs, disables
  checkout credential persistence, binds source/tag/archive identities and promotes private
  artifacts only after host, advisory, drift, extracted-package and live gates. No registry or image
  publication is enabled. Live runners enforce nonzero discovery and strict quarantine metadata;
  coverage jobs retain revision-bound host line/branch evidence.

### Added

- Runnable `doctor` example reports build, embedded Python and Blender identities and preserves
  startup failures. README diagnosis explains build-time interpreter selection and loader errors.

- `procedural_asset` creates a textured mesh, packed `.blend`, self-contained GLB and a Cycles CPU
  preview in a new output directory. An application manifest records parameters, provenance and
  output hashes; fresh-process regressions verify semantic roundtrips and partial-output handling.
  A pinned Khronos glTF validation tool supplies separate structural evidence.

- `geometry_nodes` exports two evaluated extrusion variants; `camera_turntable` saves eight keyed
  camera poses and rendered frames. Native checks cover geometry, cleanup, reopening and pixel
  reproduction. An optional pinned wheel Docker recipe provides the qualified shared-Python path.

- Task pages and an optional local asset gallery extend the public documentation artifact while
  preserving both Rustdoc paths. Gallery builds enforce manifest/source hashes, GLB validity and
  size budgets; a pinned self-hosted viewer and headless capture tool cover interactive/fallback
  behavior. Publication remains gated separately.

- **Breaking:** `BlendProject::attach_current` explicitly attaches a safe handle to the current Blender document
  after a failed or ambiguous load, or after a successful raw/external load callback advanced an
  otherwise unowned epoch. External ready epochs can be claimed exactly once; project-owned ready
  epochs reject duplicate attachment. Document-bound facade operations return the public
  `BlError::StaleDocument` error when their captured epoch is no longer current.

- **Breaking:** `PlyImporter` now carries Blender 5.2's scale, unit, axis, vertex-merge, color,
  and attribute-import options; callers using the former fieldless `PlyImporter {}` must use
  `PlyImporter::default()` or its builder. Defaults are scale `1.0`, scene-unit conversion off,
  forward `Y`, up `Z`, vertex merging off, `SRGB` colors, and attribute import on. Scale must be
  finite in `[1e-6, 1e6]`, forward/up must use distinct base axes, and colors accept only
  `NONE`/`SRGB`/`LINEAR`. `SvgImporterBuilder::build` remains an empty configuration builder for
  its optionless operator.

- Wire-neutral `domain::OperatorRequest` values plus the object-safe `runtime::OperatorExecutor`
  seam. Import/export configurations can now be planned and tested without Python, while
  `BlenderOperatorExecutor` preserves the existing live `bpy.ops` path.

- Structured `tracing` spans/events for project, asset-I/O, operator, library, context-override,
  and cleanup lifecycles. The library does not install a global subscriber.

- Generated coverage of the `bpy.types` closure reached by the hand-written layer and committed
  tests (`blr_sys`: 215 classes, 427 enums, typed collections/inheritance, no generated operators),
  plus dynamic `bpy.ops`
  dispatch and hand ergonomics for objects, meshes, curves/text, modifiers/constraints, scenes,
  materials, and `bmesh`.

- Datablock and ID ergonomics: custom ID properties (`IdExt`), typed collection membership
  (`CollectionExt`), and `.blend` library linking/appending of objects, collections,
  materials, and node groups via `BlendProject`.

- Mesh data ergonomics: named mesh attributes (`MeshAttributeExt`), evaluated-geometry
  readback (`ObjectExt::evaluated_mesh`/`with_evaluated_mesh` plus `MeshGeometryExt`
  positions/normals/triangles/polygon indices), vertex groups (`VertexGroupExt`), and shape
  keys (`ShapeKeyExt`).

- Image datablock ergonomics (`ImageExt`): create/load/lookup with existing-datablock reuse,
  plus pixel read/write, resize, and save-as.

- Armature ergonomics: rest-pose bone construction (`ObjectExt::new_armature`/`add_bones`)
  and pose-bone transform access (`PoseBoneExt`).

- Physics authoring (`ObjectPhysicsExt`): rigid bodies (with constraints and world),
  force fields, cloth/collision/soft-body, fluid, and particle systems.

- Typed node-graph ergonomics: geometry/shader/compositor/texture trees, nested node
  groups, `NodesModifier` value/attribute inputs, interface attribute hints, and the
  geometry-nodes bake API (static bakes + simulation zones).

- Typed ergonomics for the Blender 5.2 geometry bundle/closure node family: shared
  `SocketItemType`/`StructureType` vocabulary (with conversions to every generated
  `*_socket_type`/`*_structure_type` enum), item management on
  `NodeCombineBundle`/`NodeSeparateBundle`/`NodeClosureOutput`/`NodeEvaluateClosure`/
  `GeometryNodeClosureToList`, and `NodeTreeClosureExt::add_closure_zone` for paired
  closure zones.

- Simulation-zone ergonomics for Blender 5.2 geometry nodes:
  `NodeTreeSimulationExt::add_simulation_zone` (paired input/output),
  `GeometryNodeSimulationOutputExt` state-item management through the shared
  `SocketItemType` vocabulary, and typed pairing read-back. Plus prelude parity for
  `NodeSocketFloatFactor` (5.2's Principled `Roughness`/`Metallic` socket class).

- Repeat-zone ergonomics completing the zone-helper family:
  `NodeTreeRepeatExt::add_repeat_zone` (paired input/output),
  `GeometryNodeRepeatOutputExt` repeat-item management through the shared `SocketItemType`
  vocabulary, and typed pairing read-back.

### Fixed

- glTF export now validates Blender 5.2's exact `export_format` tokens ("GLB" and
  "GLTF_SEPARATE") at every dispatch seam instead of guessing an extension for invalid input.
- ABC, FBX, OBJ, PLY, and STL exporters now reject unknown or case-mismatched public
  string-backed enum tokens before request dispatch. Validation covers ABC triangulation/evaluation,
  FBX scale/object/smoothing/color/armature/path/batch, OBJ evaluation/path, PLY color, and STL
  evaluation options; accepted values follow the pinned Blender 5.2 RNA.
- Mesh primitive constructors and Edit-mode adders now prevalidate Blender 5.2 per-operator bounds
  and enums, including the rounded f32 object-add cap and torus `FloatVectorProperty` range;
  Edit-mode adders report uncertain post-entry operator failures as `BlError::PartialMutation`
  while preserving Object-mode cleanup diagnostics.
- Mesh attribute and UV bulk setters now reject every non-finite float component before touching
  Blender. Color and view-layer rollback checks now verify exact RNA identity/order/index and
  collateral collection state instead of proving only counts and active pointers; unverifiable
  restoration remains structural `BlError::PartialMutation` evidence.
- View-layer creation now requires a coherent active scene, view layer, and window; identifies the
  sole new layer by RNA identity; and restores the exact prior active layer, count, and order on
  rollback. Direct collection and armature linking synchronizes the active view layer, with a
  post-link synchronization failure reported as `BlError::PartialMutation`.
- Physics getters now distinguish active force-field and collision roles from Blender's retained
  shared `Object.pd` settings, while soft-body access stays tied to its modifier and separate
  `Object.soft` settings; retained field allocations are reused without changing caller context,
  and every dispatched first-allocation failure is classified as `PartialMutation` with exact
  before/after modifier cleanup. Force-field transitions snapshot texture/display state, track
  facade-created `Surface` modifiers by document/object identity, reject foreign or ambiguous
  Surface removal preflight, and reject `ForceFieldSpec::kind(None)` in favor of `clear_force_field`.
  Direct raw field/modifier mutation remains outside the same-epoch ownership guarantee; callers
  must reattach after a document transition before returning to the safe facade.
- Direct `NodeGroupInstance::assign_node_tree` calls now prevalidate owner, family, and recursion;
  snapshot the prior assignment; invalidate evaluated-mesh reservations at dispatch; and require
  exact RNA-identity readback. Failed, unreadable, or mismatched post-dispatch assignments receive a
  guarded exact restore and structural partial-mutation diagnostics, with restore failures paired.
- Replaced invalidatable node-item handles with keys carrying document epoch, owning node-tree
  `session_uid`, a validated node-pointer locator and type/membership witness, collection
  attribute, generation, and index. Stale keys reject before Python item access; address reuse
  caused through raw Python or undo remains outside the safe guarantee.
- Node-item property setters now snapshot the old value, invalidate evaluated-mesh reservations at
  dispatch, verify the requested readback, and restore exactly after a failed or mismatched write.
  A changed or unreadable post-dispatch observation is structural `BlError::PartialMutation`;
  restore failures preserve paired `BlError::PrimaryAndCleanup` diagnostics.
- Made BMesh, temporary context overrides, and evaluated meshes owner-aware, explicitly closable,
  and non-panicking during best-effort drop. Explicit cleanup releases cached handles, attempts
  teardown at most once, and never retries an uncertain free; `BlError::PrimaryAndCleanup`
  preserves paired failures. Evaluated-mesh clear failures poison the temporary slot until a
  lifecycle invalidation, while stale epochs, wrong owners, unavailable Python, and already
  terminal slots do not claim a teardown attempt.
- Enforced RNA-pointer ownership for modifier/particle removal and modifier creation, requiring an
  exact ordered identity delta plus RNA type readback before a modifier is returned; malformed
  post-dispatch deltas are structural partial mutations and never clean an unproven identity.
  Receiver-scoped object operators remain isolated from unrelated selection while restoring caller
  context.
- Preserved exact world transforms during reparenting, exposed per-channel keyframe outcomes, and
  prevalidated complete armature graphs before mutation.
- Narrowed Python exception suppression, checked geometry/index arithmetic, rejected invalid
  axis-angle inputs, and preserved primary plus cleanup/partial-mutation failures structurally.

## blr_sys \[0.1.0\] - unreleased

- The exact generator revision and output identity are recorded in the
  [provenance manifest](crates/blr_sys/generated/provenance.json). Recent generator updates
  preserve the committed binding bytes.
- Package metadata targets crates.io, `AndrejOrsula/blr`, and its GitHub Pages API documentation.
- Durable schema and generated-output writes use same-directory atomic replacement and file plus
  directory synchronization. Reserved IR output retains its inode-checked protocol. Unsupported
  secure-output platforms fail closed; failure after replacement can leave new bytes installed
  without proving durability. These durability changes do not alter generated binding bytes.
- Initial release of the generated raw bindings crate.
