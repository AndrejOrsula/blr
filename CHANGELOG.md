# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## blr \[0.2.0\] - unreleased

### Changed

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
- Release workflow: crate uploads now skip versions already on crates.io, require the release
  commit's Docker (live-suite) workflow to be green, and annotate drift-check skips.

### Added

- `PlyImporterBuilder::build` and `SvgImporterBuilder::build`. Both formats expose no
  operator-level options in Blender 5.2, so their configurations are empty; the builders now match
  every other format instead of leaving the type without a public `build`.
- Wire-neutral `domain::OperatorRequest` values plus the object-safe `runtime::OperatorExecutor`
  seam. Import/export configurations can now be planned and tested without Python, while
  `BlenderOperatorExecutor` preserves the existing live `bpy.ops` path.
- Structured `tracing` spans/events for project, asset-I/O, operator, library, context-override,
  and cleanup lifecycles. The library does not install a global subscriber.
- Generated coverage of the hand-layer-reachable `bpy.types` closure (`blr_sys`: 215 classes,
  427 enums, typed collections/inheritance, no generated operators), plus dynamic `bpy.ops`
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

- Replaced invalidatable node-item handles with collection-qualified generation keys that reject
  stale access before touching Blender.
- Made BMesh, temporary context overrides, and evaluated meshes owner-aware, explicitly closable,
  and non-panicking during best-effort drop; callback panics still trigger cleanup.
- Enforced RNA-pointer ownership for modifier/particle removal and isolated receiver-scoped object
  operators from unrelated selection while restoring caller context.
- Preserved exact world transforms during reparenting, exposed per-channel keyframe outcomes, and
  prevalidated complete armature graphs before mutation.
- Narrowed Python exception suppression, checked geometry/index arithmetic, rejected invalid
  axis-angle inputs, and preserved primary plus cleanup/partial-mutation failures structurally.
- `MeshExt::from_data` no longer claims the repaired data-block "has been discarded" when the
  best-effort `bpy.data.meshes.remove` fails; the returned error now states which of the two
  outcomes actually happened.

## blr_sys \[0.1.0\] - unreleased

- Initial release of the generated raw bindings crate.
