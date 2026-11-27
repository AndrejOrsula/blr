# Changelog

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Compatibility policy

Semantic Versioning covers the `blr` API. Before 1.0, breaking changes bump the minor version.

- **Facade tiers.** `blr::types`, `blr::enums` and `blr::domain` are stable; root and `blr::prelude`
  are convenience paths; `blr::raw` exposes generated bindings.
- **Crate root.** Explicit hand-layer exports without globs keep module additions out. The facade
  contract pins the namespace and public `enums`/`types`; record root changes here.
- **Dependency aliases.** `blr::{blr_sys, derive_builder, nalgebra, pyo3, semver}` and optional
  `blr::glam` expose dependency versions. Incompatible updates, including a new Blender-version
  `blr_sys`, break `blr`.
- **Enum exhaustiveness.** Enums for pinned Blender tokens break when the pin changes. Closed-set
  enums (`OperatorExecutionError`, `ObjectNameSelection`, `CameraProjection`, `MeshSnapshotNormals`,
  `TorusRadii`, `MeshSnapshotSource`, `ObjectInventoryScope`) and two-state `bool` choices stay
  exhaustive; variant changes break. Growing errors (`BlError`, `BlErrorKind`, `OperatorOutcomeError`,
  `RecipeError`), `ObjectEditState`, `GlbConversionStage` and open value/format families
  (`OperatorValue`, `MeshAttributeData`, `BlendExporter`, `BlendImporter`, `GlbPreset`) are
  `#[non_exhaustive]`: additions are non-breaking; downstream matches need a wildcard.
- **Struct exhaustiveness.** Returned read-only records (`ObjectSnapshot`,
  `ObjectEditReport`, `CameraProjectedPoint`, `MeshAttributeInfo`, `MeshAttributeSnapshot`,
  `ObjectIndexMappingEntry`, `ObservationRenderSettings`, `RenderObservation`) are
  `#[non_exhaustive]`: read fields or destructure with `..`, never literals. Caller-built values
  (`AxisAngle`, `BezierPoint`, `MeshRecipe`, `ExportRequest`, object transforms) and computation/report
  records (`CameraCalibration`, `MeshSnapshot`, keyframe outcomes, GLB reports) stay exhaustive.
  `Default` options support struct updates.

## blr [0.2.0] - unreleased

The native library and headless build recipe target Blender 5.3.0. The bindings use its RNA schema and generator revision `1591037`. The deployed browser playground uses Blender 5.2.2. MSRV is 1.92. Workspace and bridge use edition 2024 and resolver 3.

### Changed

- COLLADA and X3D import and export errors identify the unavailable format without naming an outdated Blender version.
- Gallery GLB downloads preserve the checker texture’s colors. Full-site provenance records the original recipe manifest hashes.
- Browser checks cover stale runtime inputs, gallery provenance and fallback download links.
  Rust tests verify that isolated test bodies run in the intended child process.

### Changed (breaking changes)

- PyO3 moves from 0.29.3 to 0.30.1, including the public `blr::pyo3` alias and exposed PyO3 types.
- Fallible constructors become `try_new`/`try_new_*` for `BMesh`, `TempOverride`, `MaterialExt`,
  `ImageExt`, `CollectionExt`, `CurveExt`, `TextCurveExt`, `NodeTreeNewExt`, `ViewLayerExt`, object
  constructors, view-layer copy/empty constructors and mesh primitives. `NodeTreeNewExt::new` remains
  a deprecated forwarder; other old names are removed.
- `MeshExt::replace_geometry` becomes `set_geometry`. `MeshExt::from_data(&self)` clears and
  repopulates the mesh, returning `Result<()>`; clearing removes UV layers, attributes and
  vertex-group weights. Later failures report `BlError::PartialMutation`. NURBS uses
  `NurbsOptions { order, cyclic, endpoint }`. `BMesh::with` consumes the BMesh and lends
  `BMeshScope`; writeback remains explicit.
- Named enums replace boolean choices for BMesh dissolve/spin (`LeftoverVerts`, `FaceSplit`,
  `BoundaryTear`, `SpinCopy`), tool/script registration (`ToolSeparator`, `ToolGrouping`,
  `ScriptReload`, `ScriptRefresh`), parenting/shape keys/evaluated meshes (`ParentTransform`,
  `ShapeKeySource`, `DataLayers`), spline cycles (`SplineCycle`) and primitive UVs (`PrimitiveUvs`).
  Defaults preserve the former false choices. Torus and circle/cylinder/cone fill use `TorusRadii`
  and `PrimitiveFill`. `set_observation_passes` takes `ViewLayerPasses { depth, normal, object_index }`, defaulting all fields to false.
- Tuple returns become named records: `AxisAngle { angle, axis }`, `ElementCounts { vertices, edges, faces }`, `RegistrationFunctions { register, unregister }`, and
  `ExportRequest { filepath, request }`. `axis_angle_to` now takes `&AxisAngle`.
- Read-only result records, `BlendExporter`, `BlendImporter`, `GlbPreset`, and several growing
  `OperatorOutcomeError`, `RecipeError`, `GlbConversionStage`, `ObjectEditState` and other
  error/state enums become `#[non_exhaustive]`. Read fields or destructure with `..` instead of
  constructing returned records. Downstream enum matches need a wildcard. See the
  [compatibility policy](#compatibility-policy) for exhaustive and open families.
- Project, extension-trait and observed GLB calls borrow configs; custom `BlendImport`/`BlendExport`
  implementations use `&self`. `FromStr` parses format, image, material, animation and PLY color enums.
  `FbxExporter::object_types` uses `HashSet<FbxObjectType>`. PLY shares `VertexColorMode` and aliases
  it as `PlyImportColors`. Scene and dependency-graph modes stay distinct.
  `BlendProject::append_*`/`link_*` borrow string-like slices; `SceneExt::set_active_camera` borrows
  its camera.
- `OperatorExecutor::execute` returns PyO3-free `OperatorResult`; custom formats implement
  `operator() -> BlResult<OperatorId>` and `operator_arguments()`. Dispatch validates
  `OperatorOutcome`; only Blender `{FINISHED}` succeeds. Adapter errors retain typed causes and mark
  preflight/dispatched uncertainty. `OperatorValue` adds `i64`, `u64`, `f64`; `operator_request`
  borrows inputs; `to_kwargs_raw` bridges PyO3. `BlError::DependencyError` maps to Python
  `RuntimeError` (formerly `ImportError`). Paired cleanup and partial-mutation errors chain the primary
  exception as `__cause__`.
- Safe calls require process-lifetime `BlenderSession` and owner-checked `SessionAccess`, replacing
  the unconstrained `Python` token; `BlendProject::Default` is removed. Sessions share runtime liveness and document
  generations; persistent loads invalidate state. Use `BlendProject::attach_current` after failed,
  ambiguous or raw/external loads. External ready epochs are claimable once. Pre-dispatch failures
  preserve the document; uncertain post-dispatch transitions invalidate it. `raw_python()` stays raw.
- The crate root explicitly exports hand-layer names. `blr::objects` and `blr::io` become
  `blr::types::objects` and `blr::enums::io`; generated types move to
  `blr::raw::blr_sys::bpy::types` (for example, `IDMethods`).
- Inventory fields are private; use `scope()`, `objects()`, `is_complete()` or `into_objects()`.
  `GlbConversionError` gains `stage`. Replace `PlyImporter {}` with `PlyImporter::default()` or its
  builder. Defaults are scale 1, no unit conversion/merging, forward Y, up Z, sRGB colors and
  attribute import. Scale is `[1e-6, 1e6]`; forward and up axes must differ.
- Grid primitives cap vertices at 1,048,576 (2^20), down from 10,000,000. Split dense surfaces or
  use subdivision.
- Blender 5.3 RNA changes include text `size`, brush smooth-pressure accessors, Python-object node
  internal links, split high/low asset-library progress arguments, and `auto_keymap` for
  `popover_begin__internal`. The `python` Cargo feature remains a no-op compatibility marker;
  Python support is unconditional. DAE/COLLADA and X3D types remain source-compatible, but use and
  format discovery return unsupported errors because Blender has no operators for them.
- The browser assembler accepts `--web-root web` to supply the standard lock and four source
  directories; custom layouts can still pass paths separately, and compiler/runtime/GUI receipt
  paths remain explicit. Browser source checks run before artifact-pin checks. See the
  [browser guide](web/README.md#verify-artifact-pins) and its [source checks](web/README.md#source-checks).
- The workspace README leads with the runnable cube and groups API examples by task; gallery
  examples share argument/exit handling. The [gallery procedure](scripts/asset_tools/README.md#local-gallery-procedure)
  builds four variants for each of two documentation exports. Assembly uses verified Geometry Nodes
  manifest bytes. Zone nodes validate paired outputs; the browser bridge uses one parser for headless and GUI creation.
- Exporters share destination validation. Scene-recipe rollback checks exact Blender object identity;
  mismatch diagnostics use `DatablockIdentity` for pointers and session UIDs. glTF uses the suffix
  selected by its format.
- Web checks, gallery and Pages builds use Node 26.13.1. Emscripten has its own Node pin.

### Added

- `TempOverride` closes LIFO on its owner thread; BMesh and evaluated meshes track owners and close
  explicitly. Drop cleanup is best effort; uncertain frees are never retried. `BlError::kind()` and
  `causes()` support structured recovery; operator errors retain typed causes. Lifecycle tracing adds
  no subscriber. `Debug` for `BMesh`, `BmGeom`, `BMeshScope`, `BlenderOperatorExecutor`, `SessionAccess`,
  `NodeItemCollection`, `NodeItemKey`, `EvaluatedMesh` and `TempOverride` formats Rust state without
  calling Python or affecting cleanup.
- Native data adds perspective/orthographic camera calibration; CPU color, depth, world-normal and
  object-index observations; original/evaluated mesh snapshots and topology maps; typed attributes,
  inventory, shape keys, vertex groups, images, ID properties, collections, armatures, pose bones and
  checked local transforms. Node APIs cover typed geometry, shader, compositor and texture trees,
  groups, modifier inputs, zones and node-item collections. Physics covers rigid bodies, constraints, force
  fields, cloth, collision, soft body, fluid and particles.
- Scene and GLB add PyO3-free `SceneRecipe`/`MeshRecipe` descriptions and observed import/export
  reports of effective options, conversion policy, file identity and objects. Reports may be partial;
  they promise no fidelity or rollback. Recipes hold no Blender handles or browser leases. Also added
  `SceneRecipe::iter`/`try_extend`, `MeshSnapshot::polygon_indices`,
  `GlbObjectDescription::matrix_world_rows`, `input_at_as`, `NodeExt::set_input_at`,
  `ImageExt::pack_into_blend`, `set_base_color_image`, `ObjectExt::try_from_name`, `SceneExt::try_world`,
  `NurbsOptions::default` and `BoneSpec: PartialEq`; lookup helpers distinguish absence from failure.
- Generated bindings cover the hand layer's `bpy.types` closure (215 classes, 428 enums); operators
  remain dynamically dispatched through `bpy.ops`. Examples `doctor`, `procedural_asset`,
  `geometry_nodes`, `camera_turntable` and `object_edit` demonstrate native workflows.
- Browser playground and gallery tooling changed; the browser protocol stays separate from native
  `blr`. Page Python executes trusted code, and arbitrary Blender edits may resist rollback. Artifact
  review bundles remain nonpublishable and do not authorize redistribution.

### Fixed

- A document-replacement regression failed 4 of 200 local runs (two wrong errors, two SIGSEGVs).
  `library_load_with_document_replaced_inside_exit_reports_stale_document` checks that a live runtime
  returns `BlError::StaleDocument`; `library_load_invalidated_inside_exit_reports_partial_mutation`
  checks invalidation while an override closes. Failed `__exit__` skips rollback. Loading avoids freed
  IDs and keeps paired errors; nested/raw loads remain unsupported where Blender may crash.
- The package check preserves the selected Rust toolchain in temporary workspaces. Relative targets
  and checkout paths containing spaces, quotes or backslashes work across both package stages;
  archive checks cover excluded schema, generator and performance sources.
- The browser notice marks the modified Blender runtime and linked Rust bridge as awaiting publication
  review. Runtime docs cover document-replacement errors; workflow docs cover borrowed exporters,
  Blender-image commands and the observation recipe's single JSON output.
- Headless and GUI builds check recipe identity before compiling and record it in receipts. The
  assembler accepts the pinned original GUI receipt format and validates new receipt fingerprints.
- Mutations validate finite/range-limited inputs and Blender enum tokens before dispatch, use checked
  geometry/index arithmetic, and report `BlError::PartialMutation` when dispatched writes may have
  changed data. Material/world writes verify readback and restore prior values when possible;
  vertex-group weights reject non-finite values and finite weights retain Blender's `[0, 1]` clamp.
  `ShapeKeyExt::set_positions` reports a dispatched `foreach_set` failure as partial mutation.
- Observed GLB import reports source-file replacement. Export/import token checks cover ABC, FBX,
  OBJ, PLY, STL, glTF and USD. Path validation checks shape only. Applications must confine
  untrusted paths themselves.
- Parenting rejects self/descendant cycles and preserves world transforms around evaluation. Quaternion
  increments use `current * rotation`; Euler increments convert non-XYZ modes to XYZ. Keyframing
  reports per-channel outcomes; `keyframe_transform` remains Euler-only. Use `clear_force_field` instead
  of `None` setup. Ambiguous/foreign physics modifiers remain untouched; fluid remains quarantined.
- Browser lease/reset reports relinquished datablocks and preserves shared IDs; this private protocol
  change leaves native `blr` APIs unchanged. `BlendProject::open` uses `use_scripts=False`.
  `run_bpy_code`, `run_bpy_script` and operator dispatch execute trusted code, not policy filters.
- `rustix` 1.1.6 clears advisory RUSTSEC-2026-0486. The OpenEXR decoder tree drops archived
  `paste`.
- Shortened guides and example help. The playground reports empty results and retains GLB previews
  after cancellation. Shared fixtures cover Blender rollback and browser output limits.

## blr_sys [0.1.0] - unreleased

First raw bindings release for Blender 5.3.0, generated at revision `1591037`. Keep
`BLENDER_VERSION`, schema and provenance aligned. PyO3 0.30.1 is the runtime dependency. Re-pin only
to a reviewed generator revision and matching PyO3.

### Changed

- `PyCollection::get_item` converts `obj[key]` to `T`, and `try_iter` lazily converts each item with
  fallible errors. `get` maps only `IndexError` to `None`. `get_by_key` maps only `KeyError`. Both
  propagate other Python errors.
- `PyObjectBase::{try_downcast, downcast}` and generated `impl Trait` methods require `Self: Sized`.
  These methods no longer work through `?Sized` parameters.
- Provenance records schema/provider hashes, generator revision, PyO3 version, flags and output
  identity. Schema IR sorts names; schema/output writes atomically replace and sync in the same
  directory. Unsupported platforms fail closed; a post-replacement failure may leave new bytes without
  a durability guarantee.
- The packaged generated-bindings guide identifies checkout-only schema and generator tools; its
  links and generated index are checked by the package documentation check.
- Package metadata targets crates.io, `AndrejOrsula/blr` and its GitHub Pages API documentation.
