# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## blr \[0.2.0\] - unreleased

### Changed

- The browser demo centers the runnable Rust/Python editor and scene preview, with portfolio
  demo-kit v1 light/dark styling, a header scheme toggle (dark by default) and a local pinned
  font. Static gallery assets are removed from browser assembly; the former showcase route links
  to the runnable workspace. Private native gallery tooling remains available.
- Browser bridge builds remap private workspace, cache and Rust toolchain paths to stable generic
  prefixes. Artifact qualification scans decompressed runtime bytes as well as text assets.
- Browser dependency and GUI shader builds remap their source paths, including shader headers
  compiled by Blender. Cross-built CPython uses the runtime prefix `/assets` and normalizes its
  generated configuration before packaging. Recipe checks reject missing helpers before building.
- Operator outcome failures retain their typed domain value through `BlError`. Public error kinds,
  primary-first cause traversal and distinct cleanup/validation pairs support structured recovery;
  custom executors can explicitly certify preflight or mark dispatched failures. Existing Rust
  diagnostics and Python exception text remain stable for prior variants; new variants affect
  exhaustive matches in the pre-release API.
- Object constructors reject nonfinite and unrepresentable transform inputs before changing mode.
  Legacy transform keyframing reports confirmed prior steps and preserves its failure cause.
  Render-observation budget preflight preserves held evaluated meshes when no synchronization is
  needed to reject the request.
- Camera calibration and original world-space mesh snapshots reject statically invalid inputs
  before synchronizing the dependency graph. BMesh operators and data-based collection-instance
  and armature constructors validate finite Blender-float inputs before mutation or invalidation.
- Late browser snapshot success or rejection cannot overwrite a newer document's invalidation
  state. Deferred fallback and reset completions also check their owning GUI lifecycle.
- Live-test cases have a configurable 300-second deadline with owned-process cleanup; compilation
  and enumeration remain outside that per-case deadline. Generator and schema-dump CLIs reject
  unsupported arguments before side effects. Documentation exports require output outside the
  checkout and include the object-edit source only in private full exports.
- Missing-library-name diagnostics stay within 8,192 bytes and report truncated counts while
  preserving ordinary short messages.
- Image distribution uses configurable command deadlines, reaps owned child processes after
  cancellation, and verifies Docker cleanup by captured container ID. Metadata reads allocate
  against the observed file size while retaining existing size and concurrent-change checks.
- Gallery output and runtime acquisition receipts validate their external path boundaries before
  work begins. The gallery capture server rejects symlinked artifact paths, including aliases
  within the selected site.
- Child-process test oracles verify that the requested test ran. Browser failure fixtures
  distinguish compilation, guest execution and scene validation, require specific panic and
  output-limit evidence, and attribute aborted requests to their owning cancellation or document.
- Parenting reports partial mutation when a dispatched setter fails, including a failed matrix
  restore after a successful parent assignment. Interface socket rollback retains per-resource
  identity before fallible readback and avoids ambiguous or repeated removal. Armature edit-mode
  entry reconciles an uncertain mode change and retains any cleanup error.
- Browser editor startup can retry after an invisible fatal failure, and callbacks from replaced
  instances cannot change the active editor. Blender document handlers survive repeated loads;
  a failed load stops dispatch after invalidating the previous scene lease.
- Browser Blender startup disables saved-file thumbnail previews, avoiding the unsupported
  preview path during `.blend` saves while retaining scene serialization.
- Browser assembly rejects output roots that overlap its inputs. Browser acceptance verifies all
  artifact hashes and served bytes, bounds the complete run, and checks owned-container cleanup.
- Headless runtime recipes accept the documented shared sysroot and verify a separate writable
  Emscripten cache after SDK activation. The source gate includes the new ownership regressions.
- Release preparation isolates candidate validation on ephemeral runners and keeps candidate code
  out of the trusted publishing job. The publisher reconstructs approved package bytes without
  executing candidate build scripts or Cargo configuration.
- Image distribution limits bundle and archive JSON metadata to 16 MiB. Dependency policy checks
  reject malformed wheel hashes; gallery revision inputs accept either hexadecimal letter case
  and emit lowercase provenance.
- Browser assembly versions the application module, worker, frame and stylesheet graph together,
  so a normal reload with fresh HTML can load matching code while the previous service worker
  still controls the page. Both Blender frame validators accept the verified revision query;
  exact artifact hashes and per-language drafts remain intact.
- The isolated allocator probe inherits locked registry dependencies, rejects version/checksum
  drift, and builds offline with `--locked`. Its fixtures do not run memory measurements.
- Camera projection validates directly constructed calibration dimensions, clipping, projection
  parameters and camera transforms before returning pixels. Valid translation, rotation and
  reflection remain supported.
- Geometry-node bake synchronization invalidates evaluated-mesh reservations after the view-layer
  update dispatch, including an update error, while preserving pre-dispatch lookup failures.
- Collection exclusion discards deferred mode snapshots after each setter attempt, preventing a
  later mode exit from restoring selection through objects removed from the view layer.
- Closing the browser editor while Python runs respects a declined Stop confirmation and
  disposes the editor only once after acceptance.
- Docker container joining preserves listing failures instead of reporting no active containers.
  Installer temporary-directory cleanup verifies removal and preserves any earlier failure.
- Browser example loading requests the Rust helper by the manifest's expected hash, preventing
  older HTTP-cache entries from blocking startup after deployment. A mismatched response gets one
  bounded cache-refresh attempt; exact verification and saved drafts remain intact.
- Browser isolation setup uses one marked navigation so Chrome can recover after a hard refresh
  bypasses the service worker. The bootstrap restores the original URL, preserves saved drafts,
  stops after one failed attempt, and explains when an embedding page prevents isolation.
- The experimental browser playground source adds a capability check that keeps GLB available when
  WebGPU cannot provide a usable device, streamed download progress with totals only from the
  verified manifest, separate initialization phases, automatic `blr::` helper support, Rust and
  Python drafts for the built-in examples, and automatic generated-scene replacement. Python runs
  real Blender `bpy` in editor and headless workflows. It is trusted code, and arbitrary edits to
  existing Blender state cannot be fully rolled back.
- The private `web/` consumer maintains the browser playground, standalone scene bridge,
  Rust authoring helper, shared protocol fixtures, pinned runtime recipes and artifact-only
  assembly. The demo protocol remains separate from the native `blr` API.
- Object transforms reject nonfinite inputs and computed values before assignment. Rotation
  representation/value assignment failures retain their original error and confirmed successful
  assignment count through `PartialMutation`.
- `Object_rotation_mode` is available through the hand-layer type reexports, so callers can name
  the rotation mode returned by `ModeAwareKeyframeTransformOutcome` without raw-tier imports.
- Pose-bone reads reject invalid quaternions and accept an identity axis-angle rotation with a
  zero axis. Pose rotation and shape-key coordinate writes validate values before mutation.
- Node item keys survive failed read-only creation preflight. Link rollback records a newly
  returned link's identity before reading its endpoints, so endpoint failures can remove that
  exact link. BMesh Drop releases cached vertex wrappers before freeing the BMesh.
- Render observations reject changes to scene-object identity or the captured object-index
  mapping detected after rendering or pass decoding, preserving capture-state restoration.
- Mesh attribute row decoding reserves its output fallibly. Image read documentation now
  explains complete-buffer copies and the caller's responsibility for a memory budget.
- Operator adapter documentation distinguishes concrete errors retained at the executor seam
  from diagnostic text retained when arbitrary custom errors become `BlError::DependencyError`.
- Failure traces emit bounded status and error-category fields instead of free-form `error`,
  `primary_error`, `cleanup_error` or `panic` payloads. Unknown operator status tokens appear as
  `<unknown>` in traces; returned errors retain their original diagnostic text and paired errors.
- Release artifact and performance-lock cleanup verify resource absence, report cleanup
  failures and preserve an earlier primary failure. Performance cleanup fixtures use mocked
  commands and collect no benchmark measurements.
- Workflow documentation uses the evaluated snapshot and quaternion-keyframe APIs. Full private
  documentation exports include the render-observation example; procedural GLB failures retain
  partial reports and observation diagnostics.
- Bulk float writes reserve their byte staging buffer fallibly before Python dispatch, returning
  a `ValueError` on reservation failure. Normal values and machine-byte transfer remain unchanged.
- `CameraProjectedPoint.depth` documents signed camera-axis distance. Orthographic points behind
  the camera retain negative depth and remain outside the clip range; projection behavior is unchanged.
- The gallery keeps every variant's static preview, scene, GLB, manifest and frame links available
  when catalog initialization fails. Decorative recipe thumbnails no longer repeat accessible names,
  and the failure status appears once.
- Manual Pages builds default to showcase mode.
- Image bundle verification streams inventory payloads with a 16 MiB inventory-JSON cap. Cargo
  archive records are checked against the lockfile again after selection, before claiming verification.
- Docs target, Pages container and GUI authorization-file cleanup report failures and surviving
  resources, fail otherwise successful runs, and preserve primary command failures.
- Bulk readback checks exact element sizes and byte lengths and uses fallible allocation for
  float and integer buffers, including mesh attributes and geometry.
- The node example consumes owned evaluated snapshots with requested corner normals and UVs;
  the turntable keys quaternion transforms; the procedural asset recipe records an observed
  static GLB export with portable manifest paths.
- Package staging and publisher cleanup preserve primary failures and fail successful runs when
  owned temporary paths cannot be removed or remain after a reported successful removal.
- `ObjectExt::rotate_euler` converts every non-XYZ rotation mode to XYZ before adding Euler
  components. Quaternion composition remains `current * rotation`, a local-frame increment.
- FBX, glTF and USD importers validate documented string enum tokens in builders and direct
  `operator_request` calls before Blender dispatch.
- `NodeExt::set_input_at` writes socket defaults by index, including duplicate-named inputs.
  Both input setters preserve evaluated-mesh reservations when socket lookup or value conversion
  fails before dispatch, and invalidate them after a Python assignment attempt.
- BMesh topology invalidation releases cached vertex wrappers while retaining operator arguments
  through dispatch and rejecting stale geometry tokens. Generation counters retain checked
  exhaustion behavior on the minimum supported Rust version.
- Paired camera clip/sensor assignments and pose-bone rotation assignments report dispatched
  failures as `PartialMutation`, preserving the successful-assignment count and original error.
  Earlier assigned values remain visible; each dispatched assignment invalidates evaluated meshes.
- Rustdoc clarifies scene-linear attribute colors, image buffer channels and save encoding, and
  `add_bones`' final Object mode. Live tests now cover raw document loads and handler tampering,
  transformed and empty evaluated geometry, and injected paired-setter failures.
- Showcase exports derive their identity from emitted public content, resolve recipe links under
  project subpaths, and skip Rustdoc in showcase-only mode. Browser checks reject contradictory
  renderer evidence. The pinned wheel build accepts expired signed snapshot metadata, and CI
  checks the standalone raw crate without Python on every Rust matrix entry.
- The allocator diagnostic harness rejects malformed reports and existing, symlinked or
  repository-local output destinations. Its parser and path fixtures run in the host gate.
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

- Project-bound owned object inventories, opaque document/UID selectors and typed unique-name
  selection. Checked absolute local-transform edits validate RNA precision, reject stale expected
  state, verify readback and recognize already-applied targets without another write. The
  `object_edit` example demonstrates inspection and bounded recovery without diagnostic parsing.

- Local Blender image preparation, archive verification and offline consumer checks, with
  separate source/wheel identities, captured source/notices and explicit redistribution gaps.
  Notice aliases stay within configured roots; original Cargo archives are checked against the
  copied lockfile, with missing or invalid material reported explicitly.
  Review bundles remain nonpublishable; the release workflow does not upload images.

- Owned mesh snapshots with explicit original/evaluated sources and local/world coordinates,
  validated topology mappings, optional normals and named attributes. World conversion preserves
  topology slots, reports reflections and rejects singular transforms. Attribute discovery and
  typed reads cover supported scalar, integer, Boolean, vector, color and UV storage/domains.

- `CameraCalibration` provides owned perspective or orthographic projection and world-to-camera
  data with explicit pixel conventions. `SceneExt::render_observation` captures selected color,
  depth, world normals and object indices in one Cycles CPU render, bounds EXR decoding and restores
  temporary scene settings. The `render_observation` example writes full buffers and calibration
  to a new JSON artifact.

- `ObjectExt::keyframe_transform_for_rotation_mode` selects Euler, quaternion or axis-angle
  channels from the active mode, prevalidates stored values and reports insertion outcomes and
  partial failures. Existing Euler-only keyframing and Blender interpolation remain unchanged.

- GLB static/animated presets and observed project import/export methods return effective options,
  coordinate/unit policy and owned object/file descriptions. Failures retain partial observations;
  reports do not infer conversion fidelity from operator success or promise rollback.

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
