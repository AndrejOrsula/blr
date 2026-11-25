# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Compatibility policy

This policy defines the `blr` API that Semantic Versioning applies to. Before 1.0, a breaking
change increments the minor version.

- **Facade tiers.** Named hand-written modules such as `blr::types`, `blr::enums` and
  `blr::domain` are the stable tier. The crate root and `blr::prelude` are convenience paths, and
  `blr::raw` is the explicit escape hatch to the generated bindings.
- **Crate root.** The root names every re-exported hand-layer item explicitly and has no glob
  re-exports, so adding a public item to a module does not change the root.
  `crates/blr/tests/facade_contract.rs` pins the complete root namespace and requires every public
  `enums`/`types` name to be either re-exported or reviewed as reachable only through its module.
  Every root addition or removal is recorded in this changelog.
- **Dependency aliases.** `blr::{blr_sys, derive_builder, nalgebra, pyo3, semver}` and, with the
  `glam` feature, `blr::glam` expose those crates at the versions `blr` depends on. Their versions
  are part of the `blr` API: a semver-incompatible update of any of them, including a `blr_sys`
  regenerated for another Blender release, is a breaking `blr` release.
- **Enum exhaustiveness.** Enums whose variants spell the pinned Blender release's enum tokens
  describe that release's ontology and change only with the pin, which is itself a breaking
  release. Enums that partition a closed set (`OperatorExecutionError`, `ObjectNameSelection`,
  `CameraProjection`, `MeshSnapshotNormals`, `TorusRadii`, `MeshSnapshotSource`,
  `ObjectInventoryScope`) and two-state replacements for `bool` stay exhaustive so a `match` can
  rely on every case; changing their variants is breaking. Error enums that grow with new failure
  shapes (`BlError`, `BlErrorKind`, `OperatorOutcomeError`, `RecipeError`), the outcome and phase
  enums `ObjectEditState` and `GlbConversionStage`, and open value families
  (`OperatorValue`, `MeshAttributeData`, and the format and preset families `BlendExporter`,
  `BlendImporter` and `GlbPreset`) are `#[non_exhaustive]`: adding a variant is not breaking, and
  matches outside `blr` need a wildcard arm.
- **Struct exhaustiveness.** Records that `blr` returns and callers only read (`ObjectSnapshot`, `ObjectEditReport`, `CameraProjectedPoint`, `MeshAttributeInfo`,
  `MeshAttributeSnapshot`, `ObjectIndexMappingEntry`, `ObservationRenderSettings` and
  `RenderObservation`) are `#[non_exhaustive]`: adding a field is not breaking, and code outside
  `blr` reads fields or destructures with `..` but cannot build them with a struct literal.
  Structs that callers build stay exhaustive: option structs with a `Default` keep struct-update
  syntax, and value structs with a fixed shape (`AxisAngle`, `BezierPoint`, `MeshRecipe`,
  `ExportRequest`, the object transform types) change only in a breaking release. So do records
  with methods that work without Blender, which callers also build directly to compute with or
  to test their own handling: `CameraCalibration`, `MeshSnapshot`, `KeyframeTransformOutcome`,
  `ModeAwareKeyframeTransformOutcome` and the GLB report types (`GlbObjectDescription`,
  `GlbFileObservation`, `GlbExportReport`, `GlbImportReport`, `GlbConversionError`).

## blr [0.2.0] - unreleased

### Changed

- The headless WebAssembly recipe targets Blender 5.3.0 with Emscripten 7.0.1 and CPython
  3.13.18. In headless Chrome, the Rust scene bridge returned a cube and Blender exited cleanly.
  The recipe accounts for Wasm structure alignment, fixes allocator diagnostics, and includes
  Blender’s new compositor and project startup modules. OpenEXR now uses upstream OpenJPH 0.33.0 for HTJ2K, replacing the bundled copy
  and its local workaround. Minizip-ng follows Blender's setting to omit the unused PPMd codec.
  The GUI shader build uses shaderc v2026.4 and updated Dawn/Tint.
  The frozen browser editor still requires its recorded Blender 5.2.2 build.

- CI uses Rust 1.100.0, beta 1.101.0-beta.3 and nightly-2026-11-24. The Python 3.13 lanes
  use patch release 3.13.18. The audit, deny and coverage jobs pin cargo-audit 0.23.0,
  cargo-deny 0.22.0 and cargo-llvm-cov 0.9.2.

- CI pins the current Rust setup and tool installer actions and the ShellCheck hook. The Docker
  test build no longer installs a metadata action to label an image it never publishes.

- Browser tooling uses Node 26.13.1, Playwright 1.65.1 and parse5 8.1.1. The compiler loader
  uses brotli-dec-wasm 2.3.2. The rebuilt guest authoring library has the same SHA-256.

- The hashed CI environments use pip-audit 2.10.1, pre-commit 4.7.0 and PyYAML 6.0.4.
  The pre-commit lock drops its unused typing-extensions package.

- The binding generator now uses revision `1591037`, which reproduced the complete Blender
  5.3.0 binding byte for byte.

- Native BLR now targets Blender 5.3.0. `Object::try_new_text` uses Blender's renamed `size`
  parameter to keep the text size at 1.0. In the raw bindings, `BrushMethods` replaces the
  `use_inverse_smooth_pressure` accessors with `use_smooth_pressure`. `NodeMethods::internal_links`
  returns Python objects. `WindowMethods::asset_library_status_ping_asset_file_progress` splits
  the byte count into high and low arguments, and `WindowMethods::popover_begin__internal`
  takes an additional `auto_keymap` boolean. The generated guide lists the exact signatures.

- The OpenEXR decoder moves to exr 1.74.3. Its dependency tree drops `pulp` and the archived
  `paste` macro crate, removing the need to exempt `paste` from the advisory gate.

- Internal code no longer reaches `expect` or `unreachable!` to pair cleanup errors, dispatch
  view-layer observation passes or convert rotation modes, and imports `pyo3` items by name
  instead of through `pyo3::prelude::*`; behavior and the public API are unchanged.

- The README runtime contract states that panic containment is best-effort defense in depth:
  rollback and cleanup on a caller's panic are attempted under `panic = "unwind"`, but no
  property depends on them, and code that needs restored state must return an error instead of
  panicking. Behavior is unchanged.

- Module documentation sits at the top of each module's file as `//!`, private modules without
  one gained a summary, each `use` statement imports from a distinct module, and the
  `CollisionSpec` `stickiness` and `permeability` docs describe the setting instead of restating
  its name.

- `enums::gltf` and `enums::io` declare one private leaf module per enum, named after it, instead
  of inline wrapper modules, and share one `impl_string_conversions!` macro from `enums`; every
  public path and conversion is unchanged.

- **Breaking:** `MeshExt::replace_geometry` is renamed `MeshExt::set_geometry`. The style guide
  reserves `replace_` for setters that return the old value, and this one returns `Result<()>`;
  arguments and behavior are unchanged.

- **Breaking:** `OperatorOutcomeError`, `RecipeError`, `GlbConversionStage` and
  `ObjectEditState` are `#[non_exhaustive]`, so a new failure shape, phase or edit outcome is
  not breaking; a `match` outside `blr` needs a wildcard arm.

- **Breaking:** fallible constructors are named `try_new`, as the style guide asks of a
  constructor that returns `Result`: `BMesh::try_new`, `TempOverride::try_new` and the
  `try_new` of `MaterialExt`, `ImageExt`, `CollectionExt`, `CurveExt`, `TextCurveExt`,
  `NodeTreeNewExt` and `ViewLayerExt`. Constructors named after what they create follow the
  same pattern: `ObjectExt::try_new_mesh`, `try_new_camera`, `try_new_empty`, `try_new_light`,
  `try_new_pointcloud`, `try_new_text`, `try_new_volume`, `try_new_collection_instance` and
  `try_new_armature`; `ViewLayerExt::try_new_copy` and `try_new_empty`; and
  `ObjectPrimitivesExt::try_new_mesh_primitive` with its eleven `try_new_mesh_primitive_*`
  forms. Behavior is unchanged. `NodeTreeNewExt::new` remains as a deprecated forwarder for
  callers still migrating; the other old names are removed.

- **Breaking:** the records `blr` returns for callers to read are `#[non_exhaustive]` (the list is
  in the compatibility policy above), so code outside `blr` can no longer build them with a struct
  literal and must destructure them with `..`; reading fields is unchanged.

- **Breaking:** `BlendExporter`, `BlendImporter` and `gltf::GlbPreset` are `#[non_exhaustive]`, so
  a new format or preset is not breaking; a `match` outside `blr` needs a wildcard arm.

- **Breaking:** bmesh operator flags are two-variant enums instead of `bool` parameters, so a call
  site names each choice. `BMesh::dissolve_faces` and `dissolve_edges` take `LeftoverVerts`
  (`Keep`, `Dissolve`) for `use_verts`; `dissolve_edges` and `dissolve_verts` take `FaceSplit`
  (`Merge`, `Split`) for `use_face_split`; `dissolve_verts` takes `BoundaryTear` (`Merge`, `Tear`)
  for `use_boundary_tear`; `BMesh::spin` takes `SpinCopy` (`Extrude`, `Duplicate`) for
  `use_duplicate`. `BMeshScope` forwards the same types. Each `Default` is Blender's default
  (`False`), and all four are re-exported at the crate root and in the prelude.

- **Breaking:** `bpy::utils::register_tool` takes `ToolSeparator` (`Omit`, `Before`) and
  `ToolGrouping` (`Standalone`, `WithPrevious`), and `bpy::utils::load_scripts` takes
  `ScriptReload` (`Keep`, `Reload`) and `ScriptRefresh` (`All`, `NewOnly`), instead of `bool`
  keyword flags; each `Default` is Blender's `False`.

- **Breaking:** `ObjectExt::parent_to`, `add_shape_key`, and `with_evaluated_mesh` take
  `ParentTransform` (`KeepWorld`, `Inherit`), `ShapeKeySource` (`BaseMesh`, `Mix`), and
  `DataLayers` (`Minimal`, `PreserveAll`), respectively. The poly and Bézier spline adders take
  `SplineCycle` (`Open`, `Cyclic`). Direct object and mesh primitive methods take
  `PrimitiveUvs` (`Generate`, `Skip`), including the torus methods. The two-state enums are
  exhaustive. `ViewLayerExt::set_observation_passes` takes `ViewLayerPasses { depth, normal, object_index }`, whose default disables all three flags. The new enums and the view-layer
  options are re-exported at the crate root and in the prelude.

- **Breaking:** public functions that returned anonymous tuples now return named structs, following
  the Google Rust Style Guide. `math::axis_angle_from` returns `math::AxisAngle { angle, axis }` and
  `math::axis_angle_to` takes `&AxisAngle`. `BmGeom::counts` returns
  `ElementCounts { vertices, edges, faces }`, re-exported at the crate root and in the prelude.
  `bpy::utils::register_classes_factory` and `register_submodule_factory` both return
  `bpy::utils::RegistrationFunctions { register, unregister }`; the classes factory previously
  returned the raw Python pair. `BlendExport::operator_request` and
  `BlendExporter::operator_request` return `export::ExportRequest { filepath, request }`.

- **Breaking:** PyO3 moves from 0.29.3 to 0.30.1, so the `blr::pyo3` alias and every PyO3 type in
  the public API follow. The move comes with the generator re-pin recorded under `blr_sys` below.
  The hand layer needed no source change. The browser scene bridge pins `=0.30.1`, and its notice
  inventory follows the bridge lockfile by rename: the PyO3 license files are byte-identical. The
  browser runtimes pinned in `web/assets.lock.json` were not rebuilt and still contain PyO3 0.29.3.

- Docs pages and the showcase template link the demo kit's site-root `/img/favicon.svg`, as the
  playground already does. The vendored `web/site/demo-kit/favicon.svg`, its `web/assets.lock.json`
  entry and its application-graph pin are removed, so neither site ships a private copy and the
  application-graph revision changes at the next playground build. The icon resolves only on the
  portfolio host.

- Image apt fetches retry longer: every `apt-get update` and `apt-get install` in `Dockerfile`,
  `crates/blr_sys/tools/Dockerfile.blr` and `.docker/Dockerfile.wheel` passes
  `-o Acquire::Retries=8`, and `tooling_contract.rs` requires it on each one. A short snapshot
  archive interruption no longer fails a build; an outage lasting hours still needs a rerun.

- The root and `blr_sys` READMEs link the public `AndrejOrsula/pyo3_bindgen` project instead of a
  private repository, and the `blr_sys` README names the repository-only RNA tools guide as a path
  instead of a link the package cannot resolve. `package_contract.rs` now checks that every
  relative link in both crate READMEs names a file the package ships and that no link points
  into private source.

- The browser playground's text is legible: no stylesheet rule sets text below 11 px (labels,
  buttons, badges and the footer were 7–10 px), mobile action buttons wrap instead of breaking
  their labels, and the run metrics use two columns below 560 px. The page also carries Open Graph
  and Twitter card tags pointing at the portfolio's 1200×630 light social card, and its favicon is
  the demo kit's `/img/favicon.svg`.
  `web/tests/site-presentation.test.mjs` pins the size floor and the card tags.

- `ShapeKeyExt::set_positions` returns `BlError::PartialMutation` when a dispatched
  `foreach_set` fails. Blender may already have written some coordinates, which is the
  attempted-write classification mesh-attribute writes use. Before, it returned the raw
  `BlError::PyError`. Pre-dispatch validation and fencing still fail before mutation, as before.

- Both Ubuntu image recipes install from snapshot `20261108T000000Z` and pin `ca-certificates`
  `20260816ubuntu0.24.04.2`, the security update that superseded `.1`; every other exact apt pin is
  unchanged. `tooling_contract` pins the snapshot.

- Live library tests reproduce a document replaced inside a library load's `__exit__` natively:
  with a temporary override open the runtime is terminally invalidated and the load reports
  `PartialMutation`; without one it reports `StaleDocument`.

- The browser bridge's `run_python_scene` holds the GUI operation guard, so page Python can no
  longer start a GUI scene call inside a Python scene run (whose cleanup would delete the IDs that
  call leased), and a Python scene run is refused inside a GUI scene operation.

- The browser acceptance runner creates each evidence directory with mode `0700` instead of
  `0777` and runs its container as the invoking user's UID and GID instead of a fixed `1001:1001`,
  so other local users can no longer alter evidence after a run.

- The package contract now requires the doctest READMEs that `build.rs` stages in `OUT_DIR` to
  equal the checkout's `README.md` and `crates/blr/README.md`, so a checkout that stages an empty
  root README, and thereby stops compiling its examples, fails a test.

- A library load whose runtime becomes invalid while its context is open no longer calls `__exit__`
  on that runtime, and a load that assigned `data_to` then reports `BlError::PartialMutation`
  instead of an ordinary runtime error.

- The `cargo` CI job builds without debug info, which keeps its three feature sets of test binaries
  within hosted PR runner disk, and reports the runner's free disk in its step summary.

- Guarded CI jobs may use either Linux runner pool; Docker, pre-commit, pip-audit, the
  credentialed drift job and the Docker-probing cargo and coverage jobs retain X64 pins.

- The supply-chain checker rejects YAML merge keys (`<<`) in workflows, which GitHub Actions does
  not support; anchors and aliases stay allowed, and `.pre-commit-config.yaml` keeps merge support.

- `clippy::use_self` warns (its findings in `blr` are fixed), `deny.toml` sets
  `unmaintained` and `unsound` to `all`, `wildcards` to `deny` (private path dependencies stay
  allowed) and the crates.io `allow-registry`, and ignores RUSTSEC-2024-0436 (`paste`, a proc-macro
  reached through `exr` and `pulp`, has no maintained release). Every `dtolnay/rust-toolchain` step
  moves to the canonical `stable` branch head `b725eda`, which differs from the former `master` pin
  only in defaulting `toolchain`, an input every step sets. `docker/metadata-action` names `v6.2.0`.

- **Security:** `BlendProject::open` opens files with `use_scripts=False`, so a `.blend` file's
  registered text blocks and Python drivers never auto-run, even when Blender's auto-execute
  preference is enabled; auto-execution stays off for the opened document.
  `run_bpy_code`, `run_bpy_script` and operator dispatch document that they execute trusted code
  only and are not a policy filter.

- **Breaking:** the grid primitive vertex budget drops from 10,000,000 to 1,048,576 (2^20) to bound
  Blender's construction memory; build denser surfaces from several grids or a subdivision
  modifier.

- Hand-layer implementation modules now sit behind the existing public facades. Public import
  paths remain available; explicit imports and resource-use diagnostics clarify ownership.

- The private Python helper module is named `python_helpers`. Its cleanup warnings keep implicit
  module targets; application filters for `blr::utils::pyx` should use
  `blr::foundation::python_helpers`.

- Operator and BMesh warnings also follow their moved implementation modules. Application filters
  for `blr::bpy` and `blr::bmesh` should use `blr::runtime::operator` and `blr::bmesh::owned`,
  respectively; explicit operator span names remain unchanged.

- Fluid domain, flow and effector setup rejects non-finite or overflowing Blender floats and
  integers outside the signed 32-bit range with `BlError::ValueError`, after session validation
  and before inspecting modifiers or changing Blender state. Property-specific ranges remain
  Blender's responsibility.

- Safe code that encounters a poisoned runtime or ownership-cache mutex terminally invalidates
  safe access instead of recovering potentially inconsistent contents. Fallible mutation and cleanup
  boundaries return cache failures; infallible callbacks and destructors still invalidate uncertain
  runtime state. Later safe calls require a new process. Process-thread ownership uses
  `OnceLock` and retains first-claim semantics.

- **Breaking:** `blr` targets Blender 5.2.2 and its activation guard accepts exactly `bpy` 5.2.2
  (was 5.2.0). The accepted version is now `blr_sys::BLENDER_VERSION`, the release the bindings
  were generated from, so the guard, the generated provenance and the pinned RNA schema can no
  longer disagree. `blr_sys` is regenerated from the 5.2.2 schema. The source-built image builds
  Blender `v5.2.2` with library bundle `ecbd06cf` (bundled CPython 3.13.13), and the wheel image
  installs `bpy` 5.2.2 on CPython 3.13.17. Both images move to the current Ubuntu 24.04 and
  `python:3.13.17-slim-bookworm` base digests and to apt snapshots of 2026-10-19; CI and the
  wheel workflows set up CPython 3.13.17.

- The locked and tested PyO3 release, re-exported as `blr::pyo3`, is 0.29.3 (was 0.29.2), for
  the workspace, the browser bridge and the binding generator. The requirement stays `0.29`.
  PyO3 0.29.3 keeps the supported Python range; its only removals are two FFI definitions that no
  supported Python version has (`PyExc_RecursionErrorInst`, `Py_UseClassExceptionsFlag`).

- **Breaking:** `BlError::DependencyError`, including terminal runtime invalidation, maps to
  Python `RuntimeError` (was `ImportError`). Paired cleanup and partial-mutation errors chain the
  primary failure's Python exception as `__cause__`; a cleanup failure stays in the message. The
  exception a Rust-owned context-manager body passes to `__exit__` uses the same mapping.
  Evaluated-mesh reservation errors distinguish dependency-graph invalidation from uncertain
  cleanup; graph invalidation may leave a Blender-owned temporary leaked until the next document
  replacement.

- Grid primitive creation (`new_mesh_primitive_grid`, `add_primitive_grid` and grid recipes)
  rejects a grid whose vertex count `(x_subdivisions + 1) * (y_subdivisions + 1)` exceeds the
  documented 10,000,000-vertex grid budget, with `BlError::ValueError` before any Blender state
  changes. Each count keeps Blender's own `1..=10_000_000` range; previously two in-range counts
  could request about 10^14 vertices. A grid at the budget still takes several GiB to build.

- `BLR_SYS_EMBED_NOPIE=1` is accepted only for Linux targets, in the `blr` and `blr_sys` build
  scripts and with or without the `python` feature. For any other target OS the build script now
  fails with a message naming `CARGO_CFG_TARGET_OS`, instead of emitting `-no-pie`,
  `-Wl,--export-dynamic` and Linux system libraries. Unset values and `0` are unchanged.

- **Breaking:** The crate root re-exports hand-layer items through explicit lists instead of
  `pub use enums::*` and `pub use types::*`; every item name previously reachable at the root is
  still re-exported. The globs also exposed module paths that are now reachable only through their
  parent: the `enums` submodules `alignment`, `direction_xyz`, `io`, `origin_center`,
  `origin_type` and `ply_import_colors`, and the `types` submodules `armature`, `collection`,
  `curve`, `id`, `image`, `material`, `nodes`, `objects`, `scene` and `temp_override`. Replace
  `blr::objects::…` with `blr::types::objects::…` and `blr::io::…` with `blr::enums::io::…`. A new
  facade contract test pins the root namespace.

- **Breaking:** `blr::bpy` no longer glob re-exports `blr_sys::bpy::types::*`; the generated
  newtypes, enums and `*Methods` traits are reachable through `blr::raw::blr_sys::bpy::types` (or
  the root `blr::blr_sys` alias), and the hand-layer aliases in `blr::types`, the crate root and
  `blr::prelude` are unchanged. Replace `blr::bpy::IDMethods` with
  `blr::raw::blr_sys::bpy::types::IDMethods`. `blr::bpy` keeps its dynamic helper modules, `data`
  and `evaluated_depsgraph_get`. `NodeItemKey::attribute_domain` and
  `NodeItemKey::set_attribute_domain` now spell their enum as the hand-layer alias
  `blr::types::SimulationStateItem_attribute_domain`, the same type as before.

- The runtime owns a crate-private invalidation registry: document caches and the evaluated-mesh
  dispatch fence register their hooks with it, so the runtime no longer reaches into `types`, and
  the clearing order is unchanged. `OperatorExecutionError` and `OperatorResult` are defined in
  the PyO3-free domain model, and `BlenderOperatorExecutor` beside the runtime-owned dynamic
  operator dispatch; all three keep their `blr::runtime` paths. Low-level error, result,
  thread-ownership and Python helpers sit in a crate-private foundation layer below the runtime,
  and render-observation capture sits beside the scene types, which `blr::observation`
  re-exports. The top-level modules no longer form a dependency cycle; public paths are unchanged
 .

- **Breaking:** `BlError` is `#[non_exhaustive]`, matching `BlErrorKind`. Its variants grew
  throughout 0.2.0, and later failure shapes no longer break downstream matches; a `match` outside
  `blr` needs a wildcard arm, or can branch on `BlError::kind`.

- The crate documentation lists the dependency re-exports and states that their versions are part
  of the `blr` API.

- The package-gate consumer fixture declares its own `[workspace]`, so Cargo commands run from
  `scripts/package_gate_consumer` no longer fail by attaching it to the repository workspace. The
  repository now documents its three Cargo workspaces. Dependabot keeps no entry for the fixture:
  it commits no lockfile, and its only dependency is the `blr` release under test.

- `crates/blr_sys/tools/dump_rna.py` no longer hard-codes `/ext/blender-v5.2/scripts/modules`
  when bpy's script paths lack `_rna_info`. It falls back to
  `$BLR_BLENDER_SOURCE_DIR/scripts/modules` and otherwise fails with an error naming that
  variable; the documented Docker dump sets it.

- The opt-in generated drift and enum-mirror tests write a visible `SKIPPED` line to stderr,
  bypassing libtest output capture, when `BLR_CHECK_GENERATED` is unset.

- Documentation corrections: the container's default read-only `/etc/localtime` bind and
  form-only digest check, the trusted-local Docker command for the nested-document quarantine
  probe, the browser diagnostics panel's 48 Ki UTF-16 code-unit history limit beside the
  bridge's 64 KiB output caps, the IO operators that use `DirectionXYZ` rather than `AxisEnum`,
  and native scene recipes in the crate README.

- Vertex-group assignment rejects non-finite weights before calling Blender, preventing NaN
  weights from entering mesh data. Finite weights retain Blender's existing `[0, 1]` clamping.

- Bone-plan validation compares head and tail after Blender float storage, accepting distinct
  short endpoints while rejecting coordinates that round to the same point. Blender may adjust
  very short bones when leaving Edit Mode; the previous arbitrary `1e-7` cutoff is removed.

- Boolean mesh-attribute reads reject buffers with an unexpected length, matching integer and
  floating-point readback validation.

- Material color/PBR and world background setters reject non-finite requests before accessing
  shader nodes, avoiding writes, rollback calls and cache invalidation for invalid input.

- The browser playground downloads and loads portable JSON drafts with their example, language
  and Rust entrypoint. Imports validate before mutation and preserve other drafts. Keyboard
  reverse navigation follows editor controls, and streaming diagnostics no longer form a live
  announcement region.

- The browser playground groups its diagnostics by message class in open, text-only sections under
  the same 48 Ki history limit, folding known headless Blender startup notices and the linker
  command behind closed, counted toggles. A metrics strip shows each run's compile, guest, Blender
  and preview durations and its guest Wasm, scene-command and GLB sizes. The preview toolbar shows
  only the selected mode's controls; without WebGPU support the Blender support recheck stays in GLB
  mode. Rust and Python source is highlighted beneath the unchanged editor, and the introduction
  shows the Rust, `wasm32-wasip1` guest, scene-command, Blender 5.2 and GLB pipeline, which stands
  in for the lede's Rust sentence on narrow screens. The GLB preview uses the pinned model-viewer's
  neutral environment lighting, PBR Neutral tone mapping and a contact shadow. After a lost WebGPU
  device the run phase reads "Last run complete · Blender scene state uncertain" instead of claiming
  an editable scene.

- The private bridge and the browser Rust helper include a cone's positive top radius in their
  minimum world-feature checks, retaining zero-radius tips.

- Node-group assignment walks nested groups with explicit iterator frames, so a deeply nested
  group chain can no longer overflow the Rust stack and abort the process. Lazy node iteration,
  visited pruning and error propagation are unchanged.

- Fixed-width mesh, shape-key, attribute and observation rows decode through `slice::as_chunks`.
  Node-item property setters share one borrowed helper, and transaction rollbacks borrow state
  captured before the transaction instead of cloning it. Behavior and diagnostics are unchanged.

- The workspace retires all 31 of its pedantic Clippy allowances. Public fallible functions
  document their failures under `# Errors`, widening casts use `From`, and each remaining
  deliberate heuristic finding carries a local `#[expect]` with its reason. Generated bindings
  scope their allowances on their own module.

- The workspace also enables rustc's `rust_2018_idioms`, `unused_qualifications`,
  `redundant_imports` and `missing_debug_implementations` lints. Hidden lifetimes are spelled
  `'_`, and redundant path qualifications and imports are removed. Name resolution and
  signatures are unchanged.

- Operator `StringSet` arguments convert to Python by borrow instead of cloning each set, and
  observed glTF export validates its exporter once instead of twice; error order is unchanged.

- Pure getters, consuming builders, standalone error types, and selection and projection result
  types are marked `#[must_use]`. Discarding such a value now warns; signatures are unchanged.

- Exporter and importer configurations generate `T::builder()`, `T::configure(self)` and
  `From<T> for TBuilder` through a crate-local declarative macro instead of the
  `builder_derive_more::IntoBuilder` derive, so the `builder_derive_more` dependency is removed.
  Names, signatures and behavior are unchanged; both methods are now documented and
  `#[must_use]`.

- EXR pass decoding borrows fixed channel arrays instead of allocating a name map, retaining
  channel ordering and validation errors. Collection exclusion walks use explicit traversal state
  so deep hierarchies do not grow the Rust call stack; eager child validation and write ordering
  remain unchanged. `DirectionXYZ` Python conversion now uses its static signed-axis tokens.

- The standalone package consumer owns an exclusive temporary directory and cleans it on early
  failure or unwind. Package qualification runs its tests in both feature modes and separates
  Cargo metadata JSON from diagnostic output.

- The private bridge propagates failed Blender ID identity reads instead of accepting an incomplete
  inventory. Cleanup rejects an unreadable inventory before deletion.

- The private bridge's GUI lease replacement and reset report how many leased datablocks they
  preserved and relinquished because other Blender data still uses them, such as a mesh shared with
  an Alt-D duplicate, instead of silently dropping that list. Reset returns `blr-gui-reset-v2`, Rust
  GUI creation `blr-gui-scene-v2` and GUI Python `blr-python-scene-v2`, each with a
  `relinquished` count; snapshot and headless Python keep their v1 envelopes. Relinquishing does
  not poison the bridge. Python ID inventories skip the aggregate `bpy.data.all_ids` view, which
  recorded every ID twice. The editor transport and driver require the new envelopes, and the
  editor reports relinquished data.

- The private bridge and browser guest sources follow the workspace lint standard: pedantic
  Clippy, the four rustc idiom lints and reasoned local expectations. Checked integer
  conversions replace truncating casts in the native examples. The committed guest library is
  rebuilt from the changed shared domain sources; its API, scene commands and wire format are
  unchanged.

- Library name conversions run once before opening Blender's load context, so a panicking custom
  `AsRef<str>` cannot leave that context entered. Names retain their order and borrowed contents.

- Internal enum conversions use static tokens when creating Python strings. Modifier and particle
  removal reuse identity snapshots, bone-plan validation reuses completed parent chains, and
  node-creation validation counts identity multiplicities while preserving ordered diagnostics.
  Private NURBS plans derive their point count from their validated input.

- The private browser bridge resolves and validates primitive defaults once before scene creation,
  preserving the v1 protocol, limits and lease cleanup behavior.

- Active validated finite import/export choices are now enum-typed in public fields and builders;
  `FbxExporter::object_types` is a `HashSet<FbxObjectType>`. `VertexColorMode` is shared by FBX
  and PLY; `PlyImportColors` remains an alias. Evaluation modes retain distinct scene and
  dependency-graph types and serialize to the same Blender tokens. Enum fields in direct struct
  literals and builder calls need the corresponding enum values; parse external tokens with
  `FromStr`; `FbxApplyScaleMode` uses `None`/`Units`/`Custom`/`All`, and
  `UsdTextureImportMode` uses `None`/`Pack`/`Copy`. Defaults and wire tokens are unchanged.
  Shape-specific primitive constructors and appenders remain available; their circle/cylinder/cone
  fill parameters now take `PrimitiveFill`, and their torus methods take `TorusRadii` instead of a
  string mode and four radius arguments. These are pre-release source migrations; see the root
  README for examples.

- Library append/link methods accept borrowed slices of string-like names, including `&[String]`
  and `&[&str]`; generic empty slices need an explicit element type. `BMesh::with` consumes a
  BMesh and passes a borrowed `BMeshScope` editing view to the callback. It checks cleanup after
  the callback, preserves callback plus cleanup errors on normal return, and attempts cleanup while
  unwinding panics; writeback remains explicit. Node trees add optional name and typed-node lookup.
  `OperatorArguments` adds borrowed/owned iteration, `Extend` and `FromIterator`, retaining the
  original key position on replacement and the last value.

- Object translation, Euler rotation, quaternion composition and resize reject computed setter
  values outside Blender's finite `f32` range before mutation; Euler rejection happens before a
  rotation-mode change. Finite translation or Euler increments and resize factors may exceed the
  `f32` range when the computed setter value fits.

- Import/export configurations are borrowed by project operations, extension traits and observed
  GLB workflows. `BlendImporter`/`BlendExporter` also provide borrowed `operator_request`
  forwarding for wire-neutral inspection. Migrate custom `BlendImport`/`BlendExport`
  implementations to `&self` and pass `&config` to project calls. The glTF export format, image
  format, material mode and animation mode, plus PLY import color handling, are now closed enums
  in struct literals and builders; parse external tokens with `FromStr`. `OperatorValue` now
  accepts `i64`, `u64` and `f64` without narrowing. `ObjectExt::try_from_name` and
  `SceneExt::try_world` distinguish absence from lookup failure without creating a world. Repeat
  and closure zones are typed for geometry and shader trees, while simulation zones are typed for
  geometry trees; all three retain the dynamically typed base `NodeTree` handle. See the root
  README's migration notes for examples and exact behavior.

- Browser Rust examples now use native `blr::domain::{SceneRecipe, MeshRecipe}` values and the
  existing named primitive/placement types. A privately compiled, integrity-checked WASI adapter
  submits those values to the existing v1 bridge; native implementation source remains excluded
  from the demo. Explicit scene-function/full-program entrypoints preserve legacy Rust drafts,
  while the same four Python examples remain available.

- Native scene recipes support owner-checked instantiation, common value validation and complete
  primitive preflight. Primitive values now live in the PyO3-free domain; existing public type
  paths remain compatibility reexports. Recipes contain descriptions, not Blender handles or
  browser replacement leases.

- Material textures can borrow an existing image through `set_base_color_image`, retaining the
  caller's datablock and colorspace while reusing checked graph creation and cleanup. The
  procedural recipe uses its generated image directly instead of reloading its saved PNG.

- `ImageExt::pack_into_blend` exposes Blender's no-argument packing operation without a raw
  Python call or a collision with generated `ImageMethods::pack`. Attempted-call failures retain
  their cause as partial mutations; packing does not itself save a `.blend` file.

- Format-dispatch `BlendImporter` and `BlendExporter` implement `Clone` and `Debug` for reusable
  application configurations. `derive_builder` is reexported so a downstream crate depending only
  on `blr` can name the existing builder-error payload in `BlError`.

- NURBS spline methods now take `NurbsOptions { order, cyclic, endpoint }` in place of the three
  positional arguments. This pre-release signature change makes the two boolean choices explicit;
  both weighted and unweighted methods share the same options type.

- `SceneExt::current`, `active_camera` and borrowed `set_active_camera` keep scene/camera setup on
  the session capability. Camera assignment rejects non-camera objects before mutation, accepts
  cameras outside the scene, and verifies exact identity with checked restoration on failure.

- Nodes provide typed positional `input_at_as` for duplicate socket names; node trees expose
  optional `group_interface` access without requiring a raw Python token.

- Material Base Color assignment now verifies readback and attempts restoration of the prior exact
  socket value on failure, preserving paired cleanup errors through the PBR transaction machinery.

- Curve and bone numeric preflight rejects finite values outside Blender's float representation.
  Raw axis-angle conversion normalizes finite nonzero axes robustly even at extreme magnitudes.

- `BMesh::to_mesh` preserves evaluated-mesh reservations on method-lookup failures. Attempted
  writes invalidate reservations and retain errors as `PartialMutation` with the original cause.

- Force-field distance limits, rigid-body margins and constraint breaking have symmetric boolean
  builders; toggling the flag retains its configured numeric value.

- Native primitive creation and mesh append use named `MeshPrimitive` inputs, typed fill and
  torus-radius choices, and shared placement. Shape-specific methods remain available with the
  typed fill and torus-radius arguments described above.
  `MeshExt::set_geometry` borrows geometry buffers and returns unit; legacy `from_data` retains
  its signature and diagnostics.

- Captured object inventory fields are private; migrate to `scope()`, `objects()`, `is_complete()`
  and consuming `into_objects()`. This pre-release source change protects captured uniqueness
  evidence while detached snapshots remain editable. Typed node/socket APIs reject unrelated RNA
  types at compile time using their existing generated trait bounds.

- `TempOverride::with` provides checked scoped cleanup and preserves paired body/cleanup errors.
  Thread-query documentation distinguishes owner reservation from successful runtime activation.

- Import/export retain typed rejected outcomes even when the executor returns a status set
  successfully. Node default setters retain dispatch uncertainty in `PartialMutation`, and
  clearing modifiers retains the count of earlier successful removals and the underlying failure.

- GLB import observations use stable RNA identity instead of Python-wrapper addresses.
  `GlbConversionError::stage` distinguishes preflight, operation, observation and document
  validation failures; downstream struct literals need the new field. Partial reports remain
  available, and stage classification does not certify retry safety.

- BMesh vertex insertion rejects nonfinite and Blender-float-overflow coordinates before mutation.
  Supported physics specs expose pure numeric validation and repeat it before mutation, preserving
  existing Blender range clamping and defaults. Fluid remains quarantined.

- The browser demo centers the runnable Rust/Python editor and scene preview, with portfolio
  demo-kit v1 light/dark styling, a header scheme toggle (dark by default) and a local pinned
  font. Static gallery assets are removed from browser assembly; the former showcase route links
  to the runnable workspace. Private native gallery tooling remains available.

- Browser bridge builds remap private workspace, cache and Rust toolchain paths to stable generic
  prefixes. Artifact qualification scans decompressed runtime bytes as well as text assets.

- Browser dependency and GUI shader builds remap their source paths, including shader headers
  compiled by Blender. Cross-built CPython uses the runtime prefix `/assets` and normalizes its
  generated configuration before packaging. Recipe checks reject missing helpers before building.

- The browser runtime recipe rebuilds byte-identically from its pins. Cross-built CPython takes
  `__DATE__` and `__TIME__` from the pinned archive's `SOURCE_DATE_EPOCH`, lists parent path maps
  before nested ones (Clang applies the last matching map), normalizes its installed build metadata
  and drops bytecode caches; the sysroot pin hashes the tree with its path replaced by `/assets`.
  `stage-runtime-assets.py` stages the headless asset root from `runtime-assets.lock.tsv`, and
  `gui/build-gui-bridge.sh` writes the bridge attestation GUI configure requires. Source acquisition
  also hydrates the colour-management LFS profiles. Browser acceptance uses the Playwright 1.64.1
  image that matches the probe modules.

- The headless and GUI browser runtimes are rebuilt for Blender 5.2.2 (`d13f752e3b9c`) with the
  Emscripten patch rebased onto it and the cross-built CPython sysroot moved to 3.13.16. They link
  the private bridge with the changes in this release and `serde` 1.0.229 / `serde_json` 1.0.154,
  now caret requirements with exact versions kept by `web/bridge/Cargo.lock`. The site, editor
  transport, GUI driver and native parity tools require Blender 5.2.2 and build hash
  `d13f752e3b9c`, and `web/assets.lock.json` pins the rebuilt runtimes. Headless configure reads
  the expected native CPython version from `web/runtime/pins.json`.

- The headless and GUI browser runtimes are rebuilt with Emscripten 6.0.13 (Clang 24.0.0git
  `83ee0779`, bundled Node v24.19.0), Rust `nightly-2026-10-21` and cross-built CPython 3.13.17;
  the docs.rs and runtime workflow jobs use the same nightly. The runtime no longer ships
  `ensurepip` and its bundled pip wheel. `web/runtime/pins.json` is the only record of the SDK
  identity: the GUI pins keep only their port, shader and compression pins, and both GUI verifiers
  read the headless SDK pins. Each runtime link declares the `Module` keys its frame supplies with
  `-sINCOMING_MODULE_JS_API`, because Emscripten 6.0.13 no longer reads `wasmBinary` by default;
  the GUI link also passes `-sDEFAULT_TO_CXX`, which the emdawnwebgpu port now requires. The GUI
  bridge attestation compares the receipt's observed toolchain fields with the pins instead of
  requiring an exact key set.

- Browser protocol limits are generated from `web/protocol/spec.json`. `web/build/protocol-limits.mjs`
  writes the marked limit regions in the validator, site, runtime frame, scene viewer, bridge, Rust
  helper, example checker and GUI driver, and `web/check.mjs` fails when a region is stale.
  Boundary fixtures cover each limit, the editor transport and runtime-frame tests run the real
  validator, and a selector contract test pins the element IDs the scripts query. The bridge now
  rejects an explicit `null` for another kind's parameter, matching the browser validator; `null`
  for the command's own kind still selects its default.

- Operator outcome failures retain their typed domain value through `BlError`. Public error kinds,
  primary-first cause traversal and distinct cleanup/validation pairs support structured recovery;
  custom executors can explicitly certify preflight or mark dispatched failures. Existing Rust
  diagnostics and Python exception text remain stable for prior variants. `BlError` is
  `#[non_exhaustive]`, so a `match` outside `blr` needs a wildcard arm.

- Object constructors reject nonfinite and unrepresentable transform inputs before changing mode.
  Legacy transform keyframing reports confirmed prior steps and preserves its failure cause.
  Render-observation budget preflight preserves held evaluated meshes when no synchronization is
  needed to reject the request.

- Camera calibration and original world-space mesh snapshots reject statically invalid inputs
  before synchronizing the dependency graph. BMesh operators and data-based collection-instance
  and armature constructors validate finite Blender-float inputs before mutation or invalidation.

- Late browser snapshot success or rejection cannot overwrite a newer document's invalidation
  state. Deferred fallback and reset completions also check their owning GUI lifecycle.

- The live-test triage collector applies the same per-case deadline as the gate and continues
  after a hung case. Both live runners give each case a private `TMPDIR`, report its wall time and
  peak RSS, and accept `BLR_LIVE_TEST_JOBS` (default 1) to run single-case processes concurrently
  with fail-fast draining of in-flight cases. Only a case that reached its deadline is reported as
  a deadline failure.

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

- Gallery builds require every manifest object they read, including the generated provenance, to
  carry exactly its validated keys plus the listed producer metadata keys; an unknown or missing
  key fails the build.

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

- Browser assembly writes the exact bytes it hashed for each pinned source instead of reopening
  the file after verification. It publishes the staged artifact with one rename onto an empty
  `mkdir` claim, so an interrupted run no longer leaves a partial output; the next run removes
  staging directories whose owner is provably gone (same host, boot, user and PID namespace) and
  the empty claim they recorded.

- Headless runtime recipes accept the documented shared sysroot and verify a separate writable
  Emscripten cache after SDK activation. The source gate includes the new ownership regressions.

- Release preparation validates the candidate on the trusted private runner behind its source and
  branch guards, hands artifacts between jobs through runner-local retention pinned by SHA-256
  tree digests, and keeps candidate code out of the trusted publishing job. The publisher
  reconstructs approved package bytes without executing candidate build scripts or Cargo
  configuration.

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

- The supply-chain gate requires every job in a workflow outside the named runner policies to
  declare the approved hosted-runner literal `ubuntu-24.04`; expressions, label lists, runner
  groups, other labels and a missing `runs-on` are rejected.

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
  version remains 1.92.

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
- The private web workflow's `guest-compiler` job rebuilds the browser authoring library from the
  shared `domain` sources with the pinned in-browser rustc 1.83.0-dev (`wasm32-wasip1`, edition
  2021\) and its consumer probe through `web/build/verify-authoring-library.mjs`. Compiler errors
  and committed library or receipt bytes that differ from the rebuild fail the job. The builder
  now attaches the guest compiler's diagnostic when that compiler aborts after a compile error;
  its receipt records the new builder identity, and `libblr.rlib` is unchanged.
- Two new jobs fail when an image's `ca-certificates`, `curl`, `openssl`, `libssl3t64` or `python3`
  pin is older than the newest Ubuntu or Debian security snapshot, or when the Node pin is older
  than the newest Node 24 security release.
- Dependabot also watches the `blr_sys` tool image and the pre-commit hooks; the root lockfile takes
  current patch releases, `deny.toml` allows `Unicode-3.0` for `unicode-ident` 1.0.27, and
  `docker/build-push-action` v7.4.0, `Swatinem/rust-cache` v2.9.3 and a reviewed
  `dtolnay/rust-toolchain` commit replace their pins. A contract requires every crate shared by
  the root and bridge lockfiles to resolve to the same versions; the bridge lock was refreshed to
  match, with no recorded exceptions.
- Transaction rollback reports `BlError::PartialMutation` whenever a reversible inverse fails, not
  only when an irreversible step ran; the primary error is wrapped once and every inverse failure
  stays paired in `PrimaryAndCleanup`. A plan whose inverses all succeed keeps its primary error.
- Transaction rollback binds the Blender document epoch at plan start. If a load or document
  transition replaces the document before an inverse runs, the remaining inverses are skipped,
  the error reports `PartialMutation` with the skipped count, the
  `rollback actions skipped because the Blender document changed` warning is emitted, and the
  runtime is invalidated when the outermost transaction finishes, as a non-live runtime skip does.
- Every Blender dispatch that can re-evaluate the dependency graph invalidates held evaluated-mesh
  reservations both before and after the call, including on an error or unwind, so a depsgraph
  handler or socket-update callback run during the call can no longer read a stale reservation.
  Camera frame evaluation obtains its depsgraph through the same fenced helper.

### Added

- README's **Path boundary** note: blr checks the shape of import and export paths but does not
  confine them, so applications must confine untrusted paths themselves; host tests in
  `crates/blr/tests/export_path_boundary.rs` pin the export side.

- `BlError::OperatorAdapter` and `BlErrorKind::OperatorAdapter` (`blr::error::OperatorAdapterError`):
  an unrecognised operator-adapter error keeps a text snapshot of its diagnostic source chain through
  `Error::source()` instead of collapsing into `DependencyError` text. Display text, the Python
  exception type and the tracing category are unchanged.

- `NodeItemCollection::is_empty` uses the same session and liveness checks as `len`.

- `NurbsOptions::default()` supplies Blender's new-spline defaults: order 4, non-cyclic, without
  endpoint clamping. Public fields still support explicit construction and struct update syntax.

- `MeshRecipe::with_location`, `with_rotation` and `with_scale` consuming setters change one
  placement component, and `SceneRecipe::try_extend` adds many recipes with `add`'s checks,
  reserving from the iterator's lower size bound. The first invalid recipe restores the original
  recipe and stops consumption. The four browser Rust examples drop their local placement helpers
  and keep byte-identical scene commands.

- `SceneRecipe::iter()` and borrowed/consuming `IntoIterator` implementations support ordinary
  Rust iterator consumers while preserving insertion order and moving owned recipes without clones.

- `MeshSnapshot::polygon_indices()` checks public loop spans and returns double-ended, exact-size,
  fused iteration over borrowed vertex-index slices without allocating per-polygon vectors.

- `GlbObjectDescription::matrix_world_rows()` provides a checked fixed-size row array for the
  existing nalgebra/glam conversion helpers while preserving the public nested-vector field.

- `BoneSpec` implements `PartialEq` for equality-based application configuration and tests.

- `Debug` for `BMesh`, `BmGeom`, `BMeshScope`, `BlenderOperatorExecutor`, `SessionAccess`,
  `NodeItemCollection`, `NodeItemKey`, `EvaluatedMesh` and `TempOverride`. Formatting shows
  only plain Rust state (identities, generations, counts, closed and cleanup flags, or raw
  pointers). It never calls Python `repr` or affects cleanup.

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
  force fields, cloth/collision/soft-body, fluid, and particle systems. The live `physics_fluid`
  test is quarantined on Blender 5.2.2 until its upstream Mantaflow reproduction passes.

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

- A library load whose `__exit__` runs a handler that replaces the document (Blender runs
  `blend_import_post` handlers there) no longer reads the loaded datablocks or rolls back. Those
  IDs were freed with the replaced document, so reading `data_to` was a use-after-free: the live
  test `library_load_with_document_replaced_inside_exit_reports_stale_document` failed 4 of 200
  local runs (2 with the wrong error, 2 with SIGSEGV), and a rollback ran against the replacement
  document. The load now rechecks the project's document after `__exit__` and reports
  `BlError::StaleDocument`, and an `__exit__` failure skips that rollback. Host tests pin both
  paths.

- Both lockfiles move `rustix` from 1.1.5 to 1.1.6 (through `tempfile`), clearing the unsound
  `xattr` advisory RUSTSEC-2026-0486 that failed the advisory gate.

- Three narrow live oracles now pin the value they claim. The base-color texture asserts
  the exact default colorspace (`sRGB`), not merely "not `Non-Color`". The animation render asserts
  frame files `animation0001.png` and `animation0002.png`, not two arbitrary PNGs. The Subsurf
  round-trip reads back render level 4 as well as viewport level 3.

- The `build_schema_ir.py` enum comment no longer cites the removed
  `EXTERNAL_IR_SCHEMA_ADDITIONS.md` or calls `--enum-string-backed`/`--lenient-ir` retired. It
  points to pyo3_bindgen's `docs/EXTERNAL_IR_LOWERING_CONTRACT.md`, and it separates this
  provider's per-enum fields from the generator CLI flags, which are still supported.
  `provenance.json` records the new provider hash; `blr.rs` is unchanged.

- Documentation now matches the actual cleanup and failure paths:

  - `bmesh` names `BMesh::close`/`BMesh::with` as the explicit cleanup paths and `Drop` as a best-effort fallback.
  - `remove_owned_datablock` documents that an already-absent owned ID counts as cleaned.
  - `remove_particle_system` documents that only a transaction failure restores the active index. An override-exit failure after a successful removal keeps the removal.
  - The packaged README separates the recommended single session from further owner-thread sessions sharing one runtime.
  - The runtime README covers fatal load failure after `load_pre`, and GUI `--reuse-build-dir` cache eviction.

- `scripts/perf_build.py:main` drops an unreachable second `except UnavailableEvidence` handler
 . A new fixture pins that unavailable evidence exits 3 with
  `PERF-08 evidence unavailable: …` and restores the SIGTERM handler.

- The test-only tracing capture keeps the latest value of each span field. Before, a
  `Span::record` update appended a duplicate key, so `CapturedSpan::field` returned the stale first
  value. An update now replaces the value in place, keeping first-recorded key order. A
  span-record regression covers both `field::Empty` and pre-set fields.

- `distinct_job_outcomes_exist_for_host_live_drift_and_advisory` pins each lane's outcome, as its
  name claims. Each host, drift, release-candidate and final-artifact summary step must run
  under `if: ${{ always() }}` and render the full `job.status` PASS/FAIL expression. Each Docker and
  release live step must map `success`, `failure` and `*` to its own PASS, FAIL and SKIP arm.
  Before this, hard-coded, swapped or success-only summary rows passed the test.

- Runtime fixtures prove refusals have no side effects.
  `stage-runtime-assets-fixture-test.py` asserts that re-staging over a published output leaves
  its bytes unchanged and no staging sibling. The previous check looked at an unrelated `output/x`.
  `gui/dependencies/patch-fixture-test.py` now refuses a Dawn or shaderc checkout whose `HEAD` is not
  the `pins.json` revision, and it scrubs `git rev-parse --local-env-vars` and isolates Git configuration from the caller. It reports
  `exact_pins=2` and `transformed_files=6`, the counts it actually verifies and transforms (it
  claimed `transforms=4` before). Its offline `--self-test` runs in `web/check.mjs`, and the
  GUI dependency README documents the fixture.

- The runtime and dependency-recipe guides no longer claim every dependency recipe remaps
  compiler-visible cache paths: only recipes built through `dep_common.sh`'s `em_cmake` do, and
  Brotli, Pystring and zlib still use plain flags.

- `web/build/verify-lock.mjs` rejects a lock entry with an unknown source selector or an
  unknown `external:` input category, and checks external entry paths, instead of skipping
  them for `assemble.mjs` to reject later. Both now parse selectors through one
  `parseSourceSelector` in `web/build/lib.mjs`, so the verifier also rejects a selector with
  an extra colon (`site:x:y.txt`) that assembly refuses.

- The browser runtime's Emscripten SDK and dependency sysroot pins reproduce from a cold build
  at any path. The SDK `upstream/` pin is re-recorded without the SDK cache's
  `emscripten/cache/sanity.txt`, which names whichever path an unisolated `emcc` run saw; the
  recipes always use a private `EM_CACHE`. libjpeg-turbo's embedded `BUILD` date is fixed, so
  `lib/libjpeg.a` no longer depends on the build day and the sysroot pin is unchanged.

- Node-link virtual-socket inspection propagates Python errors instead of reporting them as
  unsupported virtual sockets.

- The `run_bpy_code` file example no longer includes a missing file; it is a compiled `no_run`
  doctest.

- With `BLR_SYS_EMBED_NOPIE=1`, the Linux native bridge adds non-PIE linking and dynamic Python C
  API exports to its executable targets. This fixes live bridge imports that failed
  because `libusd_ms.so` could not resolve `PyExc_RuntimeError`. The bridge build script is now
  part of the production source closure, so changes to it invalidate existing build receipts.

- The runtime dependency verifier sorts directory traversal before hashing a tree, making its
  digest independent of filesystem traversal order. LLVM/LLD version checks read identity from
  stdout while leaving stderr visible, so Clang warnings do not cause false mismatches; command
  failures and wrong versions still fail. The `emcc --version` check runs sanity checks with a
  temporary cache and the selected `EM_CONFIG` in its child environment, clearing an inherited
  `EMCC_SKIP_SANITY_CHECK` without changing the caller's environment or SDK cache. Regression
  fixtures cover directory ordering and the tool-version checks.

- Runtime Node recipes explicitly select the pinned SDK Node.js 24.19.0 for
  `CMAKE_CROSSCOMPILING_EMULATOR` and `NODE_JS_EXECUTABLE`, and put it on `PATH` for generated
  shebang helpers. SDK activation otherwise preserves an ambient Node.js 12, which can break the
  build.

- Project-transition completion and explicit load-failure handling retain primary and cache-cleanup
  failures together as `BlError::PrimaryAndCleanup`, including callback ambiguity and epoch overflow.

- PERF-06 contention samples retain the thread-count checksum required by their validator while
  checking successful acquisitions separately.

- `blr::bpy::evaluated_depsgraph_get` now invalidates held evaluated-mesh reservations before and
  after it evaluates the graph, as the hand-layer `frame_set`, `view_layer.update` and
  `depsgraph.update` dispatches do. Evaluating a dirty graph can free evaluated data and run
  depsgraph handlers, so a temporary held across the call previously kept reading a reservation
  the evaluation could have invalidated. Acquire evaluated meshes after obtaining the graph.

- The browser authoring helper (`web/guest/blr_demo.rs`) and the example checker now bound colour
  channels after float32 rounding, as the protocol spec, the browser validator and the bridge do,
  so a channel such as `1.00000001`, which rounds to `1.0`, is accepted everywhere and
  `1.0000001` is rejected everywhere. Shared protocol fixtures cover both sides of the bound, and
  the authoring library, its receipt and the examples manifest are rebuilt.

- `Scene::set_frame`, evaluated and original object snapshots, and the camera, curve, collection,
  object-creation and bake-sync updates now invalidate evaluated-mesh reservations before
  dispatching `frame_set`, `view_layer.update` or `depsgraph.update`, as well as after. A
  frame-change or depsgraph handler that read a held `EvaluatedMesh` during the call previously
  saw a reservation the call was about to make stale; it now gets the invalidation error.

- `BlendProject::import_glb_observed` compares the source file's length and content hash before
  and after the import, successful or not, and reports a replacement still in place as an
  `Observation` failure, or keeps it alongside an `Operation` failure. Both observed GLB methods
  now document that Blender opens the file by path and that callers must keep it free of other
  writers for the call.

- `Object::parent_to` rejects a parent that is the object itself or one of its descendants
  before mutation (Blender silently cleared it), reports a parent Blender did not keep as
  `PartialMutation`, and with `keep_transform` evaluates the view layer before copying and before
  restoring the world matrix, so a child or parent moved without an evaluation keeps its world
  placement (it previously jumped by the unevaluated move).

- Surface force-field ownership records the modifier's address and name, and the facade names
  the Surface modifier it creates `Surface (blr)` (was Blender's default `Surface`). A user-added
  Surface modifier that Blender allocated at the address of a removed owned modifier, including
  one under the default name, is now rejected as foreign; a field-type transition previously
  adopted and deleted it. A replacement deliberately given the reserved name at a reused address
  cannot be told apart, because Blender exposes no other per-modifier mark.

- The `new` methods of closure, simulation, bundle and repeat items and `MaterialExt::new` now
  state that a failure after `new` returned an item removes it, and that nothing is removed when
  `new` raises or returns no item, because Blender may already have added one.

- The source-built, `blr_sys` toolchain and wheel images no longer trust the
  `emSign ECC Root CA - G3` root, which Ubuntu and Debian distrusted on 2026-10-20 after eight
  eMudhra intermediate keys were compromised (LP #2171507). The Ubuntu stages install
  `ca-certificates` 20260816ubuntu0.24.04.1 and `git` 1:2.43.0-1ubuntu7.4 from snapshot
  `20261021T000000Z`, the wheel image installs `20250419~deb12u2` from Debian snapshot
  `20261020T213255Z`, and every stage that installs `ca-certificates` fails its build if the bundle
  still contains that root. The wheel image's `certifi` moves from 2026.7.22 to 2026.10.19
  (GHSA-6q48-6c7w-9gw2), and every Python `certifi` bundle in the source-built and wheel images,
  including Blender's bundled `certifi` 2025.4.26 and pip's vendored copies, is replaced with the
  checked system bundle.

- A panic in a multi-step mutation plan, in one of its rollback actions, or in a tracing
  subscriber during rollback no longer skips the remaining rollback. Every registered inverse still
  runs in reverse order, a panicking inverse is reported as a failed rollback action, the runtime
  is terminally invalidated once the outermost plan exits, and the original panic then resumes.
  Returned errors are unchanged when nothing panics. A `panic = "abort"` build, or a second panic
  escaping a destructor during the unwind, still aborts the process.

- `BlendProject::append_*` and `link_*` convert the requested names before the project's
  document check. A name conversion that replaced the document previously ran inside the entered
  body, so the load went into the replacement document; the call now returns
  `BlError::StaleDocument` and loads nothing. A panicking conversion now panics before any `blr`
  check.

- Rollback of a failed node creation (`add_node`, `add_node_by_name`, `add_group`) now retires
  every item collection and key issued for the new node, as `remove_node` does, so a handle kept
  from the failed call cannot address a node later created at the same address. The rollback
  refuses the removal, and reports a cleanup failure, when it cannot capture the node's identity.

- A `SessionAccess` kept after the runtime was terminally invalidated, for example by a failed
  temporary-override exit, no longer reaches Python through safe operations; they return
  `BlError::DependencyError`. Operations that cross Python callbacks, user closures or cleanup check
  liveness again before continuing: a geometry-nodes bake batch stops after the call that
  invalidated the runtime and reports the completed calls as `BlError::PartialMutation`, socket
  default writes, object creation, recipe configuration, context restoration and GLB import pair a
  dispatch error with the liveness or document error, and GLB import no longer observes a document
  that replaced the importing one. Once the runtime is no longer live, rollback skips its remaining
  actions and reports them in a `BlError::DependencyError` instead of calling Python. `raw_python()`
  remains the explicit raw tier.

- The browser authoring library's receipt now records the compiler harness the build runs: the
  compiler cache manifest, the asset lock, the pinned decoder, the Playwright version and every
  module the served harness imports or starts as a worker. A changed harness input now fails
  `build_authoring_library.mjs --check`, which previously accepted a library rebuilt by a different
  harness. The committed receipt is regenerated with these inputs (`libblr.rlib` is unchanged), and
  `--check` no longer accepts a receipt without them, so the offline check catches a stale receipt
  before the `guest-compiler` job's byte comparison does.

- The source-built image and the `blr_sys` toolchain image bootstrap their CA bundle from
  Ubuntu's frozen `noble` release pocket (`ca-certificates` 20240203). They previously pinned a
  version in the mutable update pockets, which Ubuntu replaced on 2026-10-21, so every image build
  failed. The fixed apt snapshot still installs `ca-certificates` 20260601~24.04.1 and now also
  pins `openssl`, so the bootstrap's release `openssl` does not stay in the image.

- `BMesh::new` and `BMesh::from_mesh` now return `BlError::ValueError` once the process-wide
  BMesh identity space is exhausted, before creating a Blender BMesh. The 64-bit counter
  previously wrapped, so a later BMesh could reuse the identity a live `BmGeom` or `BmVert` from
  another BMesh still carries, and its owner check would accept that handle.

- `ViewLayerExt::new`, `new_copy` and `new_empty` now register removal of every layer the
  operator added before rejecting a delta of more than one layer. Previously every added layer
  stayed in the scene and only the active layer was restored, behind a paired count/order cleanup
  error; successful removal now leaves a plain `BlError::PartialMutation`. An unreadable delta
  still restores the active layer and pairs the unverified count/order as a cleanup failure.

- `NodeTreeExt::remove_node` now retires every `NodeItemCollection` and `NodeItemKey` issued for
  the node before calling Blender. Blender 5.2 reuses a removed node's address for the next node of
  the same type in the same tree, so a retained collection previously re-acquired the replacement
  and issued fresh keys for its items. Retired handles return `BlError::ValueError` before Python
  access, including after a failed removal; fetch the collection again from a live node. Removal
  outside the safe facade remains outside this guarantee.

- `MaterialExt::set_pbr` and `WorldExt::set_background` now invalidate outstanding
  evaluated-mesh reservations after every attempted socket write and restoration, before its
  readback, matching `set_base_color`. Previously a held `EvaluatedMesh` stayed usable across a
  PBR or world-background mutation and its rollback. The material and world shader setters now
  build their socket writes through one helper that performs this invalidation, so it cannot be
  omitted per socket; `NodeExt::set_input` keeps its own, already invalidating, dispatch path.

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

- Force-field rollback no longer panics when Blender removes the facade-owned `Surface` modifier
  and the restore does not recreate it. `set_force_field` and `clear_force_field` return the
  primary error paired with the cleanup error reporting that the owned modifier was not restored.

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

## blr_sys [0.1.0] - unreleased

- Added `BLENDER_VERSION`, the `(major, minor, patch)` Blender release the bindings were generated
  from. `blr` accepts exactly this `bpy` version, and the provenance contract requires
  `generated/provenance.json` and the pinned RNA schema to match it.
- Regenerated from the Blender 5.2.2 LTS RNA schema, which keeps the 1,865 types and 2,491
  operators of 5.2.0. **Breaking:** `bpy.types.WindowManager::invoke_popup` takes the new
  `auto_keymap: bool` argument. Other 5.2.2 schema changes do not alter the emitted bindings: two
  operators gain arguments (`SEQUENCER_OT_change_path.use_sequence_detection`,
  `WM_OT_drop_blend_file.use_scripts`), and operators are called dynamically.
- Regenerated with generator revision `5add806` on PyO3 0.29.3 (was `a0548d2` on 0.29.2) from
  the unchanged 5.2.2 schema; the class, enum, variant and method sets are unchanged. Added
  `PyCollection::get_item`, which converts the result of Python's `obj[key]` to `T`, and
  `PyCollection::try_iter`, a lazy iterator that converts each item fallibly. **Breaking
  (narrow):** `PyObjectBase::{try_downcast, downcast}` and the 34 generated methods that take an
  `impl Trait` parameter gain `where Self: Sized`. This makes `PyObjectBase` and the generated
  `*Methods` traits dyn-compatible, but a call through a `?Sized` type parameter no longer
  compiles. Other emitted changes do not alter the API: elided `Python<'_>` and `from_py_any`
  lifetimes, fully qualified primitive types, wider lint allowances on generated items and no
  `#[automatically_derived]` on inherent impls or trait declarations.
- Regenerated with generator revision `f20d7ae`, the next generator commit after `5add806`, from
  the same schema. The binding only gains lines: 218 `// SAFETY:` comments and `#[must_use]` on
  the 427 enum `as_py_name` methods, so discarding their result now warns. Binding SHA-256
  `2a0f2d1417f398cb18e1d3e91def67629a3c1ca2c5b38c68dabba169d95b4b59`.
- Re-pinned the generator to `pyo3_bindgen` `dev` revision `8d8df41` on PyO3 0.30.1 (was `f20d7ae`
  on 0.29.3). Regenerating from the same schema emits
  byte-identical bindings (SHA-256 unchanged), so only `pyo3_version`, the generator revision and
  the trusted workflow refs change. **Breaking:** the bindings now compile against PyO3 0.30.
- The schema IR now orders classes, enums and validation by name instead of by the RNA dump's
  JSON object key order, so an equivalent dump with reordered keys regenerates identical
  bindings. The current bindings move items within `generated/blr.rs` without changing any item.
- The exact generator revision and output identity are recorded in the
  [provenance manifest](crates/blr_sys/generated/provenance.json).
- Package metadata targets crates.io, `AndrejOrsula/blr`, and its GitHub Pages API documentation.
- Durable schema and generated-output writes use same-directory atomic replacement and file plus
  directory synchronization. Reserved IR output retains its inode-checked protocol. Unsupported
  secure-output platforms fail closed; failure after replacement can leave new bytes installed
  without proving durability. These durability changes do not alter generated binding bytes.
- Initial release of the generated raw bindings crate.
