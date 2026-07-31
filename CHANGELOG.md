# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## blr [0.2.0] - unreleased

### Changed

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

- Generated coverage of the `bpy` type/operator surface (`blr_sys`), plus hand ergonomics
  for objects, meshes, curves/text, modifiers/constraints, scenes, materials, and `bmesh`.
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

## blr_sys [0.1.0] - unreleased

- Initial release of the generated raw bindings crate.
