//! Crate-root facade contract.
//!
//! `src/lib.rs` re-exports hand-layer items through explicit lists instead of `enums::*` and
//! `types::*` globs, so a new public item no longer reaches the crate root (and every downstream
//! `use blr::*`) by accident. This test pins the complete crate-root namespace and classifies every
//! public name declared by the `enums` and `types` facades. Adding, removing, renaming or moving a
//! root name, or adding a public `enums`/`types` name, fails here until the explicit list in
//! `src/lib.rs` and the reviewed lists below agree. Record each facade change in `CHANGELOG.md`.
//!
//! The reviewed names are also imported from `blr` below, so every listed path is compile-checked
//! in addition to the source comparison.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use syn::punctuated::Punctuated;
use syn::{Attribute, Item, Meta, Token, UseTree, Visibility};

macro_rules! reviewed_root {
    (
        modules: [$($module:ident),+ $(,)?],
        dependencies: [$($dependency:ident),+ $(,)?],
        reexports: { $($source:literal => [$($name:ident),+ $(,)?]),+ $(,)? } $(,)?
    ) => {
        /// Unconditional modules declared by the crate root.
        const ROOT_MODULES: &[&str] = &[$(stringify!($module)),+];
        /// Unconditional dependency aliases (`pub use dependency;`) at the crate root.
        const DEPENDENCY_ALIASES: &[&str] = &[$(stringify!($dependency)),+];
        /// Convenience re-exports, grouped by the module path each name is re-exported from.
        const REVIEWED_REEXPORTS: &[(&str, &[&str])] = &[$(($source, &[$(stringify!($name)),+])),+];

        /// Compile-time proof that every reviewed unconditional name resolves at the crate root.
        #[allow(unused_imports, reason = "compile-only proof; the imports are never used")]
        mod reviewed_root_resolves {
            $(pub(crate) use blr::$module;)+
            $(pub(crate) use blr::$dependency;)+
            $($(pub(crate) use blr::$name;)+)+
        }
    };
}

/// Root names compiled only under a `cfg` predicate, as `(kind, name, predicate)`.
const CFG_GATED: &[(&str, &str, &str)] = &[
    ("dependency", "glam", "feature = \"glam\""),
    ("mod", "perf", "blr_perf_probe"),
];

/// Compile-time proof that the feature-gated dependency alias resolves when enabled.
#[cfg(feature = "glam")]
#[allow(
    unused_imports,
    reason = "compile-only proof; the import is never used"
)]
mod cfg_gated_root_resolves {
    pub(crate) use blr::glam;
}

/// Public `enums` and `types` names reachable only through their module path.
///
/// These submodules were root aliases only as a side effect of the former glob re-exports; their
/// items stay at the root through the explicit lists, while the modules keep one canonical path.
const MODULE_ONLY: &[(&str, &[&str])] = &[
    (
        "enums",
        &[
            "alignment",
            "direction_xyz",
            "gltf",
            "io",
            "origin_center",
            "origin_type",
            "ply_import_colors",
        ],
    ),
    (
        "types",
        &[
            "armature",
            "collection",
            "curve",
            "id",
            "image",
            "material",
            "nodes",
            "objects",
            "scene",
            "temp_override",
        ],
    ),
];

reviewed_root! {
    modules: [
        bmesh, bpy, domain, enums, export, gltf, import, library, math, observation, prelude,
        project, raw, runtime, types, utils,
    ],
    dependencies: [blr_sys, derive_builder, nalgebra, pyo3, semver],
    reexports: {
    "bmesh" => [
        Affect, BMesh, BMeshScope, BmGeom, BmVert, BoundaryTear, DeleteContext, ElementCounts, FaceSplit, LeftoverVerts, NgonMethod, QuadMethod, SpinCopy,
    ],
    "enums" => [
        AlembicNgonMethod, AlembicQuadMethod, Alignment, AxisEnum, DependencyGraphEvaluationMode,
        DirectionXYZ, ExportPathMode, FbxApplyScaleMode, FbxArmatureNodeType, FbxBatchMode,
        FbxMeshSmoothMode, FbxObjectType, GltfAnimationMode, GltfBoneHeuristic, GltfFormat,
        GltfImageFormat, GltfImportShading, GltfLightingMode, GltfMaterialMode,
        GltfNegativeFrameMode, GltfUiTab, GltfVertexColorMode, OriginCenter, OriginType,
        PlyImportColors, SceneEvaluationMode, UsdMaterialCollisionMode, UsdTextureCollisionMode,
        UsdTextureExportMode, UsdTextureImportMode, VertexColorMode,
    ],
    "project" => [
        BlendProject,
    ],
    "runtime" => [
        BlenderSession, SessionAccess,
    ],
    "types" => [
        ActionConstraint, AreaLight, Armature, ArmatureConstraint, ArrayModifier, Attribute,
        Attribute_data_type, Attribute_domain, BevelModifier, BezierPoint, Bone, BoneMethods,
        BoneSpec, BooleanModifier, Camera, Camera_type, CameraCalibration, CameraExt,
        CameraProjectedPoint, CameraProjection, CameraSolverConstraint, CastModifier,
        ChildOfConstraint, ClampToConstraint, ClothCollisionSettings, ClothCollisionSettingsMethods,
        ClothModifier, ClothModifierMethods, ClothSettings, ClothSettingsMethods, ClothSpec,
        Collection, CollectionExt, CollisionSettings, CollisionSettingsMethods, CollisionSpec,
        CompositorNodeGroup, CompositorNodeTree, Constraint, Constraint_type, ConstraintExt,
        CopyLocationConstraint, CopyRotationConstraint, CopyScaleConstraint,
        CopyTransformsConstraint, Curve, Curve_dimensions, CurveExt, DampedTrackConstraint, DataLayers,
        DecimateModifier, Depsgraph, DisplaceModifier, EditBone, EvaluatedMesh, FieldSettings,
        FieldSettings_shape, FieldSettings_type, FieldSettingsMethods, FloorConstraint,
        FluidDomainSettings, FluidDomainSettings_cache_type, FluidDomainSettings_domain_type,
        FluidDomainSettingsMethods, FluidDomainSpec, FluidEffectorSettings,
        FluidEffectorSettings_effector_type, FluidEffectorSettingsMethods, FluidEffectorSpec,
        FluidFlowSettings, FluidFlowSettings_flow_behavior, FluidFlowSettings_flow_type,
        FluidFlowSettingsMethods, FluidFlowSpec, FluidModifier, FluidModifier_fluid_type,
        FluidModifierMethods, FollowPathConstraint, FollowTrackConstraint, ForceFieldSpec,
        GeometryAttributeConstraint, GeometryNodeClosureToList, GeometryNodeClosureToListExt,
        GeometryNodeGetGeometryBundle, GeometryNodeGroup, GeometryNodeRepeatInput,
        GeometryNodeRepeatInputExt, GeometryNodeRepeatOutput, GeometryNodeRepeatOutputExt,
        GeometryNodeSetGeometryBundle, GeometryNodeSimulationInput, GeometryNodeSimulationInputExt,
        GeometryNodeSimulationOutput, GeometryNodeSimulationOutputExt, GeometryNodeTree, IdExt,
        Image, ImageExt, ImageFormatSettings_file_format, Key, KeyframeTransformOutcome,
        KinematicConstraint, Light, Light_type, LightExt, LimitDistanceConstraint,
        LimitLocationConstraint, LimitRotationConstraint, LimitScaleConstraint,
        LockedTrackConstraint, MaintainVolumeConstraint, Material, MaterialExt, Mesh,
        MeshAttributeData, MeshAttributeExt, MeshAttributeInfo, MeshAttributeSnapshot,
        MeshCoordinateSpace, MeshExt, MeshGeometryExt, MeshPolygonRange, MeshPrimitive,
        MeshPrimitivesExt, MeshSnapshot, MeshSnapshotNormals, MeshSnapshotOptions,
        MeshSnapshotSource, MirrorModifier, ModeAwareKeyframeTransformOutcome, Modifier,
        Modifier_type, ModifierExt, Node, NodeClosureInput, NodeClosureInputExt, NodeClosureOutput,
        NodeClosureOutputExt, NodeCombineBundle, NodeCombineBundleExt, NodeEvaluateClosure,
        NodeEvaluateClosureExt, NodeExt, NodeGetBundleItem, NodeGetNestedBundlePaths,
        NodeGroupInput, NodeGroupInstance, NodeGroupOutput, NodeItemCollection, NodeItemKey,
        NodeJoinBundle, NodeLink, NodeLinks, NodeSeparateBundle, NodeSeparateBundleExt, NodeSocket,
        NodeSocketBool, NodeSocketBundle, NodeSocketClosure, NodeSocketColor, NodeSocketFloat,
        NodeSocketFloatFactor, NodeSocketGeometry, NodeSocketInt, NodeSocketString,
        NodeSocketVector, NodeStoreBundleItem, NodeTree, NodeTreeClosureExt, NodeTreeExt,
        NodeTreeInterface, NodeTreeInterfaceExt, NodeTreeInterfaceSocket,
        NodeTreeInterfaceSocket_attribute_domain, NodeTreeInterfaceSocket_default_input,
        NodeTreeInterfaceSocketExt, NodeTreeNewExt, NodeTreeRepeatExt, NodeTreeSimulationExt, Nodes,
        NodesModifier, NodesModifier_bake_target, NodesModifierBake, NodesModifierBake_bake_mode,
        NodesModifierBake_bake_target, NodesModifierExt, NurbsOptions, Object, Object_mode,
        Object_rotation_mode, Object_type, ObjectExt, ObjectPhysicsExt, ObjectPrimitivesExt,
        ObjectSolverConstraint, ParentTransform, ParticleSettings, ParticleSettings_emit_from,
        ParticleSettings_physics_type, ParticleSettings_render_type, ParticleSettings_type,
        ParticleSettingsMethods, ParticleSpec, ParticleSystem, ParticleSystemMethods,
        PivotConstraint, PointLight, Pose, PoseBone, PoseBoneExt, PoseBoneMethods, PoseMethods,
        PrimitiveFill, PrimitivePlacement, PrimitiveUvs, RemeshModifier, RigidBodyConstraint,
        RigidBodyConstraint_type, RigidBodyConstraintMethods, RigidBodyConstraintSpec,
        RigidBodyObject, RigidBodyObject_collision_shape, RigidBodyObject_mesh_source,
        RigidBodyObject_type, RigidBodyObjectMethods, RigidBodySpec, RigidBodyWorld,
        RigidBodyWorldMethods, Scene, SceneExt, Screen, ShaderNodeGroup, ShaderNodeTree, ShapeKey,
        ShapeKeyExt, ShapeKeyMethods, ShapeKeySource, ShrinkwrapConstraint, ShrinkwrapModifier,
        SimpleDeformModifier, SimulationStateItem_attribute_domain, SocketItemType,
        SoftBodySettings, SoftBodySettingsMethods, SoftBodySpec, SolidifyModifier, SpaceView3D,
        SplineCycle, SplineIKConstraint, SpotLight, StretchToConstraint, StructureType, SubsurfModifier,
        SunLight, TempOverride, TextCurve, TextCurve_align_x, TextCurveExt, TextureNodeTree,
        TorusRadii, TrackToConstraint, TrackToConstraint_track_axis, TrackToConstraint_up_axis,
        TransformCacheConstraint, TransformConstraint, VertexGroup, VertexGroupAssign,
        VertexGroupExt, VertexGroupMethods, VertexGroups, ViewLayer, ViewLayerExt, ViewLayerPasses, WaveModifier,
        WeldModifier, Window, WireframeModifier, World, WorldExt,
    ],
    "utils" => [
        error, result, thread_safety,
    ],
    "utils::error" => [
        BlError,
    ],
    "utils::result" => [
        BlResult,
    ],
    "utils::version" => [
        bpy_version, bpy_version_major, bpy_version_minor, bpy_version_patch,
    ],
    },
}

const UPDATE_HINT: &str = "update the explicit re-export list in src/lib.rs and the reviewed lists \
in tests/facade_contract.rs together, and record the facade change in CHANGELOG.md";

/// Public names declared by one module file, each rendered as `kind path [cfg(predicate)]`.
#[derive(Debug, Default)]
struct Namespace {
    entries: BTreeSet<String>,
    reexports: Vec<(String, String)>,
    globs: Vec<String>,
}

impl Namespace {
    fn insert(&mut self, kind: &str, path: &str, cfg: Option<&str>) {
        let entry = match cfg {
            Some(predicate) => format!("{kind} {path} [cfg({predicate})]"),
            None => format!("{kind} {path}"),
        };
        assert!(
            self.entries.insert(entry.clone()),
            "duplicate public name {entry}"
        );
    }

    fn names(&self) -> BTreeSet<String> {
        self.entries
            .iter()
            .map(|entry| {
                let path = entry.split(' ').nth(1).expect("entry has a path");
                path.rsplit("::")
                    .next()
                    .expect("path has a name")
                    .to_owned()
            })
            .collect()
    }
}

/// Rejects a `cfg_attr` that can change an item's existence or visibility; a docs.rs
/// `cfg_attr(docsrs, doc(...))` only changes rendered documentation and stays allowed.
fn reject_api_cfg_attr(attributes: &[Attribute]) {
    for attribute in attributes
        .iter()
        .filter(|attribute| attribute.path().is_ident("cfg_attr"))
    {
        let arguments = attribute
            .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .unwrap_or_else(|error| panic!("unparseable `cfg_attr`: {error}"));
        let attached: Vec<&Meta> = arguments.iter().skip(1).collect();
        assert!(
            !attached.is_empty() && attached.iter().all(|meta| meta.path().is_ident("doc")),
            "a facade item's `cfg_attr` may only attach `doc(...)`; express API conditions with \
             `cfg` so this contract records them"
        );
    }
}

fn cfg_predicate(attributes: &[Attribute]) -> Option<String> {
    reject_api_cfg_attr(attributes);
    let predicates: Vec<String> = attributes
        .iter()
        .filter(|attribute| attribute.path().is_ident("cfg"))
        .map(|attribute| match &attribute.meta {
            Meta::List(list) => list.tokens.to_string(),
            Meta::Path(_) | Meta::NameValue(_) => {
                panic!("a `cfg` attribute must take a parenthesized predicate")
            }
        })
        .collect();
    (!predicates.is_empty()).then(|| predicates.join(", "))
}

fn collect_use(tree: &UseTree, prefix: &mut Vec<String>, cfg: Option<&str>, out: &mut Namespace) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            collect_use(&path.tree, prefix, cfg, out);
            prefix.pop();
        }
        UseTree::Name(name) if name.ident == "self" => {
            let (name, source) = prefix
                .split_last()
                .expect("`self` import has a parent path");
            record_use(source, name, cfg, out);
        }
        UseTree::Name(name) => record_use(prefix, &name.ident.to_string(), cfg, out),
        UseTree::Rename(rename) => record_use(prefix, &rename.rename.to_string(), cfg, out),
        UseTree::Glob(_) => out.globs.push(format!("{}::*", prefix.join("::"))),
        UseTree::Group(group) => {
            for item in &group.items {
                collect_use(item, prefix, cfg, out);
            }
        }
    }
}

fn record_use(source: &[String], name: &str, cfg: Option<&str>, out: &mut Namespace) {
    if source.is_empty() {
        out.insert("dependency", name, cfg);
    } else {
        let source = source.join("::");
        out.insert("use", &format!("{source}::{name}"), cfg);
        out.reexports.push((source, name.to_owned()));
    }
}

/// Public names declared directly in one module file, ignoring restricted visibility.
fn public_namespace(relative: &str) -> Namespace {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
    let file = syn::parse_file(&text)
        .unwrap_or_else(|error| panic!("failed to parse {}: {error}", path.display()));
    let mut namespace = Namespace::default();
    for item in &file.items {
        let (visibility, kind, name, attributes) = match item {
            Item::Mod(item) => (&item.vis, "mod", item.ident.to_string(), &item.attrs),
            Item::Use(item) => {
                if matches!(item.vis, Visibility::Public(_)) {
                    let cfg = cfg_predicate(&item.attrs);
                    collect_use(&item.tree, &mut Vec::new(), cfg.as_deref(), &mut namespace);
                }
                continue;
            }
            Item::Macro(item) => {
                let exported = item
                    .attrs
                    .iter()
                    .any(|attribute| attribute.path().is_ident("macro_export"));
                assert!(
                    item.mac.path.is_ident("macro_rules"),
                    "{relative}: item macro `{}!` can emit public names this contract cannot \
                     see; declare facade items directly",
                    item.mac
                        .path
                        .segments
                        .iter()
                        .map(|segment| segment.ident.to_string())
                        .collect::<Vec<_>>()
                        .join("::")
                );
                if let (true, Some(ident)) = (exported, &item.ident) {
                    namespace.insert(
                        "macro",
                        &ident.to_string(),
                        cfg_predicate(&item.attrs).as_deref(),
                    );
                }
                continue;
            }
            Item::Const(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::Enum(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::ExternCrate(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::Fn(item) => (&item.vis, "item", item.sig.ident.to_string(), &item.attrs),
            Item::Static(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::Struct(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::Trait(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::TraitAlias(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::Type(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            Item::Union(item) => (&item.vis, "item", item.ident.to_string(), &item.attrs),
            _ => continue,
        };
        reject_api_cfg_attr(attributes);
        if matches!(visibility, Visibility::Public(_)) {
            namespace.insert(kind, &name, cfg_predicate(attributes).as_deref());
        }
    }
    namespace
}

fn reviewed_root_entries() -> BTreeSet<String> {
    let mut reviewed = Namespace::default();
    for module in ROOT_MODULES {
        reviewed.insert("mod", module, None);
    }
    for dependency in DEPENDENCY_ALIASES {
        reviewed.insert("dependency", dependency, None);
    }
    for (source, names) in REVIEWED_REEXPORTS {
        for name in *names {
            reviewed.insert("use", &format!("{source}::{name}"), None);
        }
    }
    for (kind, name, predicate) in CFG_GATED {
        reviewed.insert(kind, name, Some(predicate));
    }
    reviewed.entries
}

fn describe(entries: &BTreeSet<&String>) -> String {
    entries
        .iter()
        .flat_map(|entry| ["\n  ", entry.as_str()])
        .collect()
}

#[test]
fn crate_root_namespace_matches_the_reviewed_list() {
    let root = public_namespace("src/lib.rs");
    assert!(
        root.globs.is_empty(),
        "the crate root must not glob re-export {:?}; list each name explicitly and {UPDATE_HINT}",
        root.globs
    );
    let reviewed = reviewed_root_entries();
    let unreviewed: BTreeSet<_> = root.entries.difference(&reviewed).collect();
    let missing: BTreeSet<_> = reviewed.difference(&root.entries).collect();
    assert!(
        unreviewed.is_empty() && missing.is_empty(),
        "crate-root namespace changed; {UPDATE_HINT}\nnot reviewed:{}\nreviewed but absent:{}",
        describe(&unreviewed),
        describe(&missing),
    );
}

#[test]
fn every_public_enums_and_types_name_is_classified() {
    let root = public_namespace("src/lib.rs");
    for (module, module_only) in MODULE_ONLY {
        let namespace = public_namespace(&format!("src/{module}/mod.rs"));
        assert!(
            namespace.globs.is_empty(),
            "`{module}` must list its re-exports explicitly, found {:?}",
            namespace.globs
        );
        let declared = namespace.names();
        let at_root: BTreeSet<String> = root
            .reexports
            .iter()
            .filter(|(source, _)| source == module)
            .map(|(_, name)| name.clone())
            .collect();
        let module_only: BTreeSet<String> =
            module_only.iter().map(|&name| name.to_owned()).collect();

        let unclassified: Vec<_> = declared
            .iter()
            .filter(|name| !at_root.contains(*name) && !module_only.contains(*name))
            .map(|name| format!("{module}::{name}"))
            .collect();
        assert!(
            unclassified.is_empty(),
            "public names are neither re-exported from the crate root nor reviewed as module-only: \
             {unclassified:?}; {UPDATE_HINT}"
        );
        let stale: Vec<_> = module_only.difference(&declared).collect();
        assert!(
            stale.is_empty(),
            "module-only names no longer declared by `{module}`: {stale:?}"
        );
        let both: Vec<_> = module_only.intersection(&at_root).collect();
        assert!(
            both.is_empty(),
            "`{module}` names are both module-only and root re-exports: {both:?}"
        );
    }
}

/// `blr::bpy` is the dynamic helper module. Generated `bpy.types` items are reachable only through
/// the explicit `blr::raw::blr_sys` escape hatch and the reviewed hand-layer aliases, so the module
/// must not glob re-export them (or anything else) again.
#[test]
fn bpy_module_does_not_glob_reexport_generated_items() {
    let namespace = public_namespace("src/bpy/mod.rs");
    assert!(
        namespace.globs.is_empty(),
        "`bpy` must not glob re-export {:?}; name generated items through \
         `blr::raw::blr_sys::bpy::types` and record the facade change in CHANGELOG.md",
        namespace.globs
    );
    let reexports: BTreeSet<String> = namespace
        .reexports
        .iter()
        .map(|(source, name)| format!("{source}::{name}"))
        .collect();
    let reviewed: BTreeSet<String> = ["blr_sys::bpy::data", "context::evaluated_depsgraph_get"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        reexports, reviewed,
        "`bpy` re-exports changed; review them and record the facade change in CHANGELOG.md"
    );
}
