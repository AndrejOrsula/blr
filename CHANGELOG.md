# Changelog

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Compatibility policy

Semantic Versioning covers the `blr` API below. Before 1.0, breaking changes bump the minor version.

- **Facade tiers.** Named modules such as `blr::types`, `blr::enums` and `blr::domain` are stable.
  The root and `blr::prelude` are convenience paths. `blr::raw` exposes generated bindings.
- **Crate root.** Explicit hand-layer exports and no globs keep module additions out of the root.
  The facade contract pins its namespace and reviews public `enums`/`types` names. Record root changes
  in the changelog.
- **Dependency aliases.** `blr::{blr_sys, derive_builder, nalgebra, pyo3, semver}` and, with
  `glam`, `blr::glam` expose versions `blr` uses. Incompatible updates, including a new
  Blender-version `blr_sys`, break `blr`.
- **Enum exhaustiveness.** Enums spelling Blender's pinned tokens break when the pin changes.
  Closed-set enums (`OperatorExecutionError`, `ObjectNameSelection`,
  `CameraProjection`, `MeshSnapshotNormals`, `TorusRadii`, `MeshSnapshotSource`,
  `ObjectInventoryScope`) and two-state `bool` replacements stay exhaustive. Variant changes break.
  Growing error enums (`BlError`, `BlErrorKind`, `OperatorOutcomeError`,
  `RecipeError`), `ObjectEditState`, `GlbConversionStage`, and open value/format families
  (`OperatorValue`, `MeshAttributeData`, `BlendExporter`, `BlendImporter`, `GlbPreset`) are
  `#[non_exhaustive]`: added variants are non-breaking, but downstream matches need a wildcard.
- **Struct exhaustiveness.** Returned read-only records (`ObjectSnapshot`,
  `ObjectEditReport`, `CameraProjectedPoint`, `MeshAttributeInfo`, `MeshAttributeSnapshot`,
  `ObjectIndexMappingEntry`, `ObservationRenderSettings`, `RenderObservation`) are
  `#[non_exhaustive]`: read fields or destructure with `..`, never construct literals. Caller-built
  fixed-shape values (`AxisAngle`, `BezierPoint`, `MeshRecipe`, `ExportRequest`, object transforms)
  and computation/report records (`CameraCalibration`, `MeshSnapshot`, keyframe outcomes and GLB
  report types) stay exhaustive. `Default` options support struct updates.

## blr [0.2.0] - unreleased

The native and headless-browser target is Blender 5.3.0, with bindings from RNA revision `1591037`.
The frozen browser editor uses Blender 5.2.2. MSRV is 1.92. Workspace and bridge use edition 2024
and resolver 3.

### Changed (breaking changes)

- PyO3 moves from 0.29.3 to 0.30.1, including the public `blr::pyo3` alias and exposed PyO3 types.
- Rename fallible constructors to `try_new`/`try_new_*` for `BMesh`, `TempOverride`, `MaterialExt`,
  `ImageExt`, `CollectionExt`, `CurveExt`, `TextCurveExt`, `NodeTreeNewExt`,
  `ViewLayerExt`, object constructors, view-layer copy/empty constructors, and mesh primitives.
  `NodeTreeNewExt::new` remains a deprecated forwarder. Other old names are removed.
- `MeshExt::replace_geometry` becomes `set_geometry`. `MeshExt::from_data` takes `&self`, clears
  and repopulates the mesh, and returns `Result<()>`. Clearing removes UV layers, attributes and
  vertex-group weights. Later failures report `BlError::PartialMutation`. NURBS arguments use
  `NurbsOptions { order, cyclic, endpoint }`. `BMesh::with` consumes the BMesh and lends
  `BMeshScope`. Writeback remains explicit.
- Named enums replace boolean choices for BMesh dissolve/spin (`LeftoverVerts`, `FaceSplit`,
  `BoundaryTear`, `SpinCopy`), tool/script registration (`ToolSeparator`, `ToolGrouping`,
  `ScriptReload`, `ScriptRefresh`), parenting/shape keys/evaluated meshes (`ParentTransform`,
  `ShapeKeySource`, `DataLayers`), spline cycles (`SplineCycle`) and primitive UVs (`PrimitiveUvs`).
  Defaults preserve previous false choices. Torus sizes use `TorusRadii`. Circle/cylinder/cone fills
  use `PrimitiveFill`. `set_observation_passes` takes `ViewLayerPasses { depth, normal, object_index }`.
  All fields default to false.
- Tuple returns become `AxisAngle { angle, axis }`, `ElementCounts { vertices, edges, faces }`,
  `RegistrationFunctions { register, unregister }` and `ExportRequest { filepath, request }`.
  `axis_angle_to` takes `&AxisAngle`.
- Read-only records, `BlendExporter`, `BlendImporter`, `GlbPreset`, and growing
  `OperatorOutcomeError`, `RecipeError`, `GlbConversionStage`, `ObjectEditState` and other
  error/state enums become `#[non_exhaustive]`. Read fields or destructure with `..` instead of
  constructing returned records. Downstream enum matches need a wildcard. See the
  [compatibility policy](#compatibility-policy) for exhaustive and open families.
- Project, extension-trait and observed GLB calls borrow configs. Custom `BlendImport`/`BlendExport`
  implementations use `&self`. Enums represent format, image, material, animation and PLY color
  choices, parsed from strings with `FromStr`. `FbxExporter::object_types` uses `HashSet<FbxObjectType>`.
  PLY shares `VertexColorMode`, with `PlyImportColors` as an alias. Scene and dependency-graph modes
  stay distinct. `BlendProject::append_*`/`link_*` borrow string-like slices.
  `SceneExt::set_active_camera` borrows its camera.
- `OperatorExecutor::execute` returns PyO3-free `OperatorResult`. Custom formats implement
  `operator() -> BlResult<OperatorId>` and `operator_arguments()`. Dispatch validates
  `OperatorOutcome`. Only Blender's `{FINISHED}` succeeds. Adapter errors retain typed causes and
  mark preflight or dispatched uncertainty. `OperatorValue` adds `i64`, `u64` and `f64`.
  `operator_request` borrows inputs for inspection. `to_kwargs_raw` bridges PyO3.
  `BlError::DependencyError` maps to Python `RuntimeError`, formerly `ImportError`. Paired cleanup
  and partial-mutation errors chain the primary exception as `__cause__`.
- Safe calls require process-lifetime `BlenderSession` and owner-checked `SessionAccess`, replacing
  the unconstrained `Python` token. `BlendProject::Default` is removed. Sessions share runtime
  liveness and document generations, and persistent loads invalidate state. Use
  `BlendProject::attach_current` after failed, ambiguous or raw/external loads. External ready epochs
  can be claimed once. Pre-dispatch failures preserve the ready document. Uncertain post-dispatch
  transitions invalidate it. `raw_python()` remains raw.
- The crate root now explicitly exports hand-layer names. Former paths `blr::objects` and `blr::io`
  are now `blr::types::objects` and `blr::enums::io`. Generated types move to
  `blr::raw::blr_sys::bpy::types` (for example, `IDMethods`).
- Captured inventory fields are private. Use `scope()`, `objects()`, `is_complete()` or
  `into_objects()`. `GlbConversionError` gains `stage`. Replace `PlyImporter {}` with
  `PlyImporter::default()` or its builder. Defaults: scale 1, no unit conversion or merging,
  forward Y, up Z, sRGB colors and attribute import. Scale range is `[1e-6, 1e6]`. Forward and up
  axes must differ.
- Grid primitives now cap total vertices at 1,048,576 (2^20), down from 10,000,000. Split dense
  surfaces across grids or use subdivision.
- Blender 5.3 RNA changes include text `size`, brush smooth-pressure accessors, Python-object node
  internal links, split high/low asset-library progress arguments and `auto_keymap` for
  `popover_begin__internal`. The `python` feature remains a no-op marker because Python support is
  unconditional. DAE/COLLADA and X3D types remain source-compatible, but use and format discovery
  return unsupported errors because Blender has no operators for them.

### Added

- `TempOverride` closes in LIFO order on its owner thread. BMesh and evaluated meshes track their
  owner and can close explicitly. Drop cleanup is best effort and uncertain frees are never retried.
  `BlError::kind()` and `causes()` support structured recovery. Operator errors retain typed causes.
  BLR adds lifecycle tracing without installing a subscriber. `Debug` for `BMesh`, `BmGeom`,
  `BMeshScope`, `BlenderOperatorExecutor`, `SessionAccess`, `NodeItemCollection`, `NodeItemKey`,
  `EvaluatedMesh` and `TempOverride` formats Rust state without calling Python or affecting cleanup.
- Native data APIs add perspective and orthographic camera calibration, CPU color/depth/world-normal/
  object-index observations, original/evaluated mesh snapshots and topology maps. They also add typed
  attributes, object inventory, shape keys, vertex groups, images, ID properties, collections,
  armatures, pose bones and checked local transforms. Node APIs support typed geometry, shader,
  compositor and texture trees, groups, modifier inputs, zones and node-item collections. Physics
  APIs cover rigid bodies, constraints, force fields, cloth, collision, soft body, fluid and particles.
- Scene and GLB APIs add PyO3-free `SceneRecipe`/`MeshRecipe` descriptions and observed import/export
  reports with effective options, conversion policy, file identity and object descriptions. Reports
  may be partial and do not promise fidelity or rollback. Recipes hold no Blender handles or browser
  leases. Other additions: `SceneRecipe::iter`/`try_extend`, `MeshSnapshot::polygon_indices`,
  `GlbObjectDescription::matrix_world_rows`, `input_at_as`, `NodeExt::set_input_at`,
  `ImageExt::pack_into_blend` and `set_base_color_image`. `ObjectExt::try_from_name` and
  `SceneExt::try_world` distinguish absence from lookup failure. `NurbsOptions::default` and
  `BoneSpec: PartialEq` support typed workflows.
- Generated bindings cover the hand layer's `bpy.types` closure (215 classes and 428 enums). Operators
  remain dynamically dispatched through `bpy.ops`. The `doctor`, `procedural_asset`,
  `geometry_nodes`, `camera_turntable` and `object_edit` examples demonstrate native workflows.
- Browser playground and local gallery tooling changed. The browser protocol stays separate from
  native `blr`. Page Python executes trusted code, and arbitrary edits to Blender state may resist
  rollback. Artifact review bundles remain nonpublishable and do not authorize redistribution.

### Fixed

- Library loading detects document replacement after `__exit__`, reports `BlError::StaleDocument`,
  avoids freed IDs and skips rollback when exit fails. It retains primary and cleanup errors. Nested
  and raw loads remain unsupported where Blender may crash before returning.
- Mutations validate finite/range-limited inputs and Blender enum tokens, use checked geometry/index
  arithmetic and report `BlError::PartialMutation` when writes may have changed data. Material/world
  writes verify readback and restore prior values when possible. Vertex-group weights reject non-finite values and
  retain Blender's `[0, 1]` clamp. `ShapeKeyExt::set_positions` reports dispatched `foreach_set`
  failures as partial mutation.
- Observed GLB import reports source-file replacement. Export/import token checks cover ABC, FBX,
  OBJ, PLY, STL, glTF and USD. Path validation checks shape only. Applications must confine
  untrusted paths themselves.
- Parenting rejects self/descendant cycles and preserves world transforms around evaluation.
  Quaternion increments use `current * rotation`. Euler increments convert non-XYZ modes to XYZ.
  Keyframing reports per-channel outcomes, while `keyframe_transform` remains Euler-only.
  `None` force-field setup is rejected in favor of `clear_force_field`. Ambiguous or foreign physics modifiers are not removed.
  Fluid remains quarantined.
- Browser lease/reset reports relinquished datablocks and preserves shared IDs. This private
  protocol change does not alter native `blr` APIs. `BlendProject::open` uses `use_scripts=False`.
  `run_bpy_code`, `run_bpy_script` and operator dispatch execute trusted code, not policy filters.
- `rustix` 1.1.6 clears advisory RUSTSEC-2026-0486. The OpenEXR decoder tree drops archived
  `paste`.
- Shortened guides and example help. The playground reports empty results and keeps previous GLB
  previews available after cancellation. Shared fixtures cover Blender rollback and browser output limits.

## blr_sys [0.1.0] - unreleased

First raw bindings release for Blender 5.3.0, generated at revision `1591037`. Keep
`BLENDER_VERSION`, schema and provenance aligned. PyO3 0.30.1 is the runtime dependency. Re-pin only
to a reviewed generator revision and matching PyO3.

### Changed

- `PyCollection::get_item` converts `obj[key]` to `T`, and `try_iter` lazily converts each item with
  fallible errors. `get` maps only `IndexError` to `None`. `get_by_key` maps only `KeyError`. Both
  propagate other Python errors.
- `PyObjectBase::{try_downcast, downcast}` and generated `impl Trait` methods require `Self: Sized`.
  these methods no longer work through `?Sized` parameters.
- Provenance records schema/provider hashes, generator revision, PyO3 version, flags and output
  identity. Schema IR sorts names for stable output. Schema/output writes use same-directory atomic
  replacement and sync. Unsupported platforms fail closed. A post-replacement failure can leave new
  bytes without proven durability.
- Package metadata targets crates.io, `AndrejOrsula/blr` and its GitHub Pages API documentation.
