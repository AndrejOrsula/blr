#!/usr/bin/env python3
"""blr RNA -> generic pyo3_bindgen ``SchemaIr`` provider.

``rna_5_2.json`` (Blender-specific) -> a GENERIC ``SchemaIr`` JSON wrapped in
the versioned external-IR envelope
(``{"schema_version": 1, "schema": {"modules": [...]}}``) consumed by the
pyo3_bindgen external schema-source seam (``Codegen::modules_from_ir`` / CLI
``--ir``). The envelope is the pinned generator's current wire contract
(``docs/EXTERNAL_IR_LOWERING_CONTRACT.md``, validated by its checked-in
``schemas/schema_ir.v1.json``); the inner document itself stays version-free.

The emitted IR is 100% generic: only modules / classes / enums / functions /
properties with **Python-style annotation strings**. No Blender/RNA vocabulary
appears in the pyo3_bindgen-facing JSON (the ``bpy`` / ``bpy.types`` / ``bpy.ops``
names are ordinary dotted Python module paths, exactly like any other binding
target). The RNA->IR translation is the blr-side provider; pyo3_bindgen never
sees RNA.

Layout emitted:
  bpy                      (package; module-level `data`/`context` anchor getters)
   └── bpy.types           (package; USED_TYPES + ancestor closure + their enums)

The full input's ``bpy.ops`` tree and classes outside the audited reachable closure are
deliberately omitted. The hand layer calls operators dynamically with keyword dictionaries.

Class properties/methods are direct-only (inherited members are filtered out via
the RNA `.bases` chain); ``base_classes`` drives the emitted trait-supertrait
inheritance hierarchy.

Usage: build_schema_ir.py [rna_5_2.json] [schema_ir.json]
"""
import json
import os
import sys

SCHEMA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "schema")
src_path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(SCHEMA, "rna_5_2.json")
out_path = sys.argv[2] if len(sys.argv) > 2 else os.path.join(SCHEMA, "schema_ir.json")

src = json.load(open(src_path))
types = src["types"]
ops = src["operators"]
known = set(types.keys())

# ---------------------------------------------------------------------------
# Surface reduction (blocklist by omission): emit only the `bpy.types` classes the
# `blr` hand-layer can actually reach; drop everything else.
#
# WHY: the pinned RNA schema defines ~1865 classes, the vast majority of which
# `blr` never touches -- whole editor / UI / theme / VSE / grease-pencil / motion-
# tracking subsystems and the enormous node catalog. Emitting them all bloats
# `generated/blr.rs` with dead surface. `blr` reaches a datablock either by NAMING
# its type (constructing it, `.extract()`-ing into it, or calling a typed method on
# it) or DYNAMICALLY (getattr + `call_method` on a live handle, then extracting into
# a named element type -- e.g. `bpy.data.images.new(...).extract::<Image>()`).
# Dynamic access does not depend on a generated binding for the *container*, so the
# set of classes worth emitting is exactly: the types blr names, plus their
# ancestors (so inherited methods stay in each newtype's supertrait chain).
#
# WHY IT STAYS SOUND: pyo3_bindgen degrades every *reference* to an omitted type to
# an untyped `Py<PyAny>` -- property/parameter/return refs are gated by `known`
# below (they become `Any`/`list[Any]`), and the engine's own resolver falls back to
# `PyAny` for anything not in scope. So no dangling type is ever emitted. The one
# hard rule is base classes: a dangling *base* is a fatal `validate_class_bases`
# error, so we keep the full ancestor closure and re-filter `base_classes` through
# the survivors in the class loop below. Correctness is then verified by compiling
# `blr` against the reduced surface (`cargo check -p blr`, which fails on any typed
# use of a dropped class) and by the live bpy test suite. If blr starts using a new
# type, add it to USED_TYPES and regenerate.
#
# USED_TYPES = blr's directly-referenced `bpy.types` surface, audited from
# crates/blr/src, crates/blr/tests, and the committed crates/blr_sys tests
# (cr2/cr34/cr5/cr76/runtime_bpy).
USED_TYPES = {
    "Action",
    "ActionConstraint",
    "AnnotationLayer",
    "Area",
    "AreaLight",
    "Armature",
    "ArmatureConstraint",
    "ArrayModifier",
    "AssetLibraryReference",
    "AssetRepresentation",
    "Attribute",
    "BevelModifier",
    "BlendData",
    "Bone",
    "BooleanModifier",
    "Brush",
    "Camera",
    "CameraSolverConstraint",
    "CastModifier",
    "ChildOfConstraint",
    "ClampToConstraint",
    "ClothCollisionSettings",
    "ClothModifier",
    "ClothSettings",
    "Collection",
    "CollisionModifier",
    "CollisionSettings",
    "CompositorNodeGroup",
    "CompositorNodeTree",
    "Constraint",
    "Context",
    "CopyLocationConstraint",
    "CopyRotationConstraint",
    "CopyScaleConstraint",
    "CopyTransformsConstraint",
    "Curve",
    "Curves",
    "DampedTrackConstraint",
    "DecimateModifier",
    "Depsgraph",
    "DisplaceModifier",
    "DynamicPaintModifier",
    "EditBone",
    "FCurve",
    "FieldSettings",
    "FileSelectEntry",
    "FloorConstraint",
    "FluidDomainSettings",
    "FluidEffectorSettings",
    "FluidFlowSettings",
    "FluidModifier",
    "FollowPathConstraint",
    "FollowTrackConstraint",
    "FreestyleLineStyle",
    "GeometryAttributeConstraint",
    "GeometryNodeClosureToList",
    "GeometryNodeClosureToListItem",
    "GeometryNodeGetGeometryBundle",
    "GeometryNodeGroup",
    "GeometryNodeRepeatInput",
    "GeometryNodeRepeatOutput",
    "GeometryNodeSetGeometryBundle",
    "GeometryNodeSimulationInput",
    "GeometryNodeSimulationOutput",
    "GeometryNodeTree",
    "GizmoGroup",
    "GreasePencil",
    "ID",
    "Image",
    "Key",
    "Keyframe",
    "KinematicConstraint",
    "Lattice",
    "LayerCollection",
    "Light",
    "LightProbe",
    "LimitDistanceConstraint",
    "LimitLocationConstraint",
    "LimitRotationConstraint",
    "LimitScaleConstraint",
    "LockedTrackConstraint",
    "MaintainVolumeConstraint",
    "Mask",
    "Material",
    "MaterialSlot",
    "Mesh",
    "MetaBall",
    "MirrorModifier",
    "Modifier",
    "MovieClip",
    "MovieTrackingTrack",
    "NlaStrip",
    "NlaTrack",
    "Node",
    "NodeClosureInput",
    "NodeClosureInputItem",
    "NodeClosureOutput",
    "NodeClosureOutputItem",
    "NodeCombineBundle",
    "NodeCombineBundleItem",
    "NodeEvaluateClosure",
    "NodeEvaluateClosureInputItem",
    "NodeEvaluateClosureOutputItem",
    "NodeGetBundleItem",
    "NodeGetNestedBundlePaths",
    "NodeGroupInput",
    "NodeGroupOutput",
    "NodeJoinBundle",
    "NodeLink",
    "NodeLinks",
    "Nodes",
    "NodeSeparateBundle",
    "NodeSeparateBundleItem",
    "NodesModifier",
    "NodesModifierBake",
    "NodeSocket",
    "NodeSocketBool",
    "NodeSocketBundle",
    "NodeSocketClosure",
    "NodeSocketColor",
    "NodeSocketFloat",
    "NodeSocketFloatFactor",
    "NodeSocketGeometry",
    "NodeSocketInt",
    "NodeSocketString",
    "NodeSocketVector",
    "NodeStoreBundleItem",
    "NodeTree",
    "NodeTreeInterface",
    "NodeTreeInterfaceSocket",
    "Object",
    "ObjectSolverConstraint",
    "Operator",
    "ParticleSettings",
    "ParticleSystem",
    "PivotConstraint",
    "PointCloud",
    "PointLight",
    "Pose",
    "PoseBone",
    "Preferences",
    "Property",
    "Region",
    "RegionView3D",
    "RemeshModifier",
    "RepeatItem",
    "RigidBodyConstraint",
    "RigidBodyObject",
    "RigidBodyWorld",
    "Scene",
    "Screen",
    "ShaderNodeBackground",
    "ShaderNodeBsdfPrincipled",
    "ShaderNodeGroup",
    "ShaderNodeNormalMap",
    "ShaderNodeTexEnvironment",
    "ShaderNodeTexImage",
    "ShaderNodeTree",
    "ShapeKey",
    "ShrinkwrapConstraint",
    "ShrinkwrapModifier",
    "SimpleDeformModifier",
    "SimulationStateItem",
    "SoftBodyModifier",
    "SoftBodySettings",
    "SolidifyModifier",
    "Space",
    "SpaceView3D",
    "Speaker",
    "SplineIKConstraint",
    "SpotLight",
    "StretchToConstraint",
    "Strip",
    "StripModifier",
    "SubsurfModifier",
    "SunLight",
    "Text",
    "TextCurve",
    "Texture",
    "TextureNodeTree",
    "TextureSlot",
    "ToolSettings",
    "TrackToConstraint",
    "TransformCacheConstraint",
    "TransformConstraint",
    "UIList",
    "VertexGroup",
    "VertexGroups",
    "ViewLayer",
    "Volume",
    "WaveModifier",
    "WeldModifier",
    "Window",
    "WindowManager",
    "WireframeModifier",
    "WorkSpace",
    "World",
    # extra types implied by used *Methods traits but not named as structs
    "ImageFormatSettings",
    "RenderSettings",
    # blr's own integration-test types (reached via the `bpy::types::*` glob)
    "CompositorNodeBlur",
    "CompositorNodeRLayers",
    "GeometryNodeBake",
    "GeometryNodeExtrudeMesh",
    "GeometryNodeSetPosition",
    "ShaderNodeMath",
    # committed blr_sys tests (cr2_inheritance / cr34_upcast_downcast / cr76_arrays_flagset)
    "CompositorNodeZcombine",
    "CompositorNode",
    "NodeInternal",
    "AssetShelf",
    # mesh-geometry element types read by the runtime_bpy smoke test as typed
    # PyCollections (mesh.vertices -> PyCollection<MeshVertex>, mesh.polygons -> ...);
    # keeping them preserves typed mesh-geometry access instead of degrading to Vec<Any>.
    "MeshVertex",
    "MeshPolygon",
}

# USED_TYPES_ABSENCE_ALLOWLIST: the ONLY sanctioned way to keep a USED_TYPES entry
# that is absent from the pinned schema (e.g. an audited type that disappeared
# upstream mid-re-pin, kept while the hand layer migrates off it). Every entry MUST
# carry a comment naming the divergence and its removal condition. It is EMPTY
# because the pinned Blender 5.2.0 schema satisfies every audited entry; do not add
# to it without recording the reason.
USED_TYPES_ABSENCE_ALLOWLIST = set()

# BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES=1 downgrades the absence hard-error to the
# legacy warning. It exists ONLY for test harnesses that feed this provider a tiny
# synthetic schema in which the real USED_TYPES are absent by construction (the
# `enum_variant_mirror_matches_generator` gate in
# crates/blr_sys/tests/generated_drift.rs). Production, drift-gate, and
# regeneration invocations must never set it; the default is strict.
_allow_absent = os.environ.get("BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES") == "1"

# The allowlist itself must not rot: every entry must name a real USED_TYPES member
# that is genuinely absent (schema-independent membership first, so a stale entry
# fails even under the synthetic-schema escape).
_stale_allow = sorted(t for t in USED_TYPES_ABSENCE_ALLOWLIST if t not in USED_TYPES)
if _stale_allow:
    print(
        "ERROR: USED_TYPES_ABSENCE_ALLOWLIST entries are not USED_TYPES members: %s"
        % ", ".join(_stale_allow),
        file=sys.stderr,
    )
    sys.exit(1)

_missing = sorted(t for t in USED_TYPES if t not in known)
_tolerated = [t for t in _missing if t in USED_TYPES_ABSENCE_ALLOWLIST]
_fatal = [t for t in _missing if t not in USED_TYPES_ABSENCE_ALLOWLIST]
if _tolerated:
    print(
        "NOTE: %d USED_TYPES absent from the schema but allowlisted "
        "(USED_TYPES_ABSENCE_ALLOWLIST): %s" % (len(_tolerated), ", ".join(_tolerated)),
        file=sys.stderr,
    )
if not _allow_absent:
    _satisfied_allow = sorted(t for t in USED_TYPES_ABSENCE_ALLOWLIST if t in known)
    if _satisfied_allow:
        print(
            "ERROR: USED_TYPES_ABSENCE_ALLOWLIST entries are present in the schema "
            "(stale allowlist; remove them): %s" % ", ".join(_satisfied_allow),
            file=sys.stderr,
        )
        sys.exit(1)
if _fatal:
    if _allow_absent:
        print(
            "WARNING: %d USED_TYPES absent from the schema (tolerated because "
            "BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES=1; synthetic-schema harnesses "
            "only): %s" % (len(_fatal), ", ".join(_fatal)),
            file=sys.stderr,
        )
    else:
        # A typo or an upstream rename would silently drop a class blr needs — the
        # emit would degrade its references to PyAny and the break would surface
        # later as a cryptic missing-type `cargo check` failure (or not at all).
        # Fail the emit instead; the keep-set is audited data, not trust-me data.
        print(
            "ERROR: %d USED_TYPES entries are absent from the schema: %s\n"
            "Fix the entry (typo or upstream rename), or record a deliberate "
            "divergence in USED_TYPES_ABSENCE_ALLOWLIST with a comment. Test "
            "harnesses driving a synthetic schema may set "
            "BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES=1 instead."
            % (len(_fatal), ", ".join(_fatal)),
            file=sys.stderr,
        )
        sys.exit(1)

# Keep the used types plus their transitive ancestors (`bases` is already the full
# ancestor closure per RNA), then restrict `types`/`known` to the survivors.
keep = set(USED_TYPES)
for _name in USED_TYPES:
    keep.update(types.get(_name, {}).get("bases", []))
keep &= known
types = {name: info for name, info in types.items() if name in keep}
known = set(types.keys())

# RNA scalar -> Python-style annotation token.
SCALAR = {"float": "float", "int": "int", "boolean": "bool", "string": "str"}

# Collected generic enums, keyed by their dotted name (deduped).
enums = {}

# Enum-level blocklist: a few RNA enum properties enumerate Blender's entire built-in
# icon set -- 1033 variants each -- purely as UI metadata (`bl_icon` on nodes/trees,
# `icon` on Property). `blr` never reads them, and each expands to a ~3k-line generated
# enum (variants + FromPyObject + as_py_name), so they dominate what remains of the
# enum surface. Suppressing them here degrades those properties to a plain `str` (their
# owner classes stay). Keyed by dotted enum name (`<Class>_<prop>`).
ENUM_BLOCKLIST = {
    "bpy.types.Node_bl_icon",
    "bpy.types.NodeTree_bl_icon",
    "bpy.types.Property_icon",
}


def sanitize_variant(py_name):
    """Predict pyo3_bindgen's `enum_variant_ident` so we can drop empties and dedup
    colliding enum variants *before* emission (the enum builder hard-rejects a
    collision or an unrepresentable member, aborting the whole emit).

    This mirrors only the ASCII subset of the generator's rule -- which is all the
    pinned Blender RNA enums exercise (every member is ASCII). The generator diverges
    on inputs the schema never contains: it NFC-normalizes, keeps Unicode letters
    (`café` -> `Café`, unlike this ASCII-only mirror; a lone `é` it keeps, this drops), and renames a
    reserved `self` to `VSelf` (this yields `Self`). So if a non-ASCII or `self` enum
    member ever appears, this mirror must be upgraded to match. The
    `enum_variant_mirror_matches_generator` test
    (crates/blr_sys/tests/generated_drift.rs)
    and the drift gate guard the real surface. See pyo3_bindgen
    `syntax::naming::enum_variant_ident`."""
    out = []
    upper_next = True
    for ch in py_name:
        if ch.isascii() and ch.isalnum():
            if not out and ch.isdigit():
                out.append("V")
            out.append(ch.upper() if upper_next else ch.lower())
            upper_next = False
        else:
            upper_next = True
    return "".join(out)


def type_anno(p):
    """RNA property/arg -> generic Python-style annotation string."""
    t = p.get("type")
    ft = p.get("fixed_type")
    if t == "pointer":
        return "bpy.types." + ft if (ft and ft in known) else "Any"
    if t == "collection":
        # A homogeneous RNA collection (implements __len__/__iter__/__getitem__)
        # binds to the generic `PyCollection<Element>` ergonomic wrapper via the
        # `typing.Collection[...]` annotation. Keep the standard spelling qualified:
        # this module also defines Blender's `bpy.types.Collection`, whose local name
        # otherwise correctly shadows the generic collection-protocol annotation.
        # Only emitted when the element type is known; otherwise fall back to the
        # plain `list[Any]` (array/untyped fallback).
        if ft and ft in known:
            return "typing.Collection[bpy.types." + ft + "]"
        return "list[Any]"
    if t == "enum":
        # Enum-typed *parameters/returns* fall back to plain strings; only class
        # *properties* are wired to generated enum newtypes (see `register_enum`).
        return "str"
    if t in ("float", "int", "boolean"):
        base = SCALAR[t]
        if p.get("is_array"):
            # Fixed-shape numeric array -> `Array[<elem>; d1, d2, ...]` (lowers
            # to a Rust `[T; N]` / `[[T; N]; M]`). RNA pads `array_dimensions` with
            # trailing zeros (e.g. (3,0,0)=vec3, (4,4,0)=mat4); strip them. A dynamic
            # array (is_array but no concrete dims, e.g. Image.pixels with
            # array_length 0) keeps `list[<elem>]` -> Vec.
            dims = [d for d in (p.get("array_dimensions") or []) if d]
            if dims:
                return "Array[" + base + "; " + ", ".join(str(d) for d in dims) + "]"
            return "list[" + base + "]"
        return base
    if t == "string":
        return "list[str]" if p.get("is_array") else "str"
    return "Any"


def register_enum(class_name, prop):
    """Build (and memoize) a generic enum for an enum-typed property. Returns the
    enum's dotted name if it has >=1 usable variant, else None (-> plain string)."""
    items = prop.get("enum_items", []) or []
    enum_name = "bpy.types." + class_name + "_" + prop["identifier"]
    if enum_name in ENUM_BLOCKLIST:
        return None  # never-used icon metadata -> plain `str`
    seen = set()
    variants = []
    for item in items:
        py_name = item[0] if isinstance(item, (list, tuple)) else item
        ident = sanitize_variant(py_name)
        if not ident or ident in seen:
            continue  # Drop empty or colliding sanitized identifiers.
        seen.add(ident)
        variants.append({"py_name": py_name, "value_repr": repr(py_name)})
    if not variants:
        return None
    enums.setdefault(
        enum_name,
        {
            "name": enum_name,
            "kind": "Enum",
            "variants": variants,
            "aliases": [],
            "is_flag": bool(prop.get("is_enum_flag")),
            "is_open": False,
            # RNA enum properties hold the member STRING (`obj.rotation_mode == 'XYZ'`);
            # no importable Python enum class exists behind them, so every enum mirrors
            # string-backed. Flag enums additionally sign off `plain_mirror`: the typed
            # `HashSet<Enum>` set-property lowering already carries the set semantics, so
            # a plain mirror enum is the correct ELEMENT type under strict validation.
            # Both fields are the per-enum successors of the retired document-wide
            # `--enum-string-backed` / `--lenient-ir` flags (EXTERNAL_IR_SCHEMA_ADDITIONS.md).
            "string_backed": True,
            **({"plain_mirror": True} if prop.get("is_enum_flag") else {}),
        },
    )
    return enum_name


def prop_ir(class_name, p):
    if p.get("type") == "enum":
        enum_name = register_enum(class_name, p)
        if enum_name and p.get("is_enum_flag"):
            # A flag enum is a Python `set` of members. The
            # enum itself is still generated normally (variants + str round-trip);
            # the property binds to a `set[<EnumName>]` -> Rust `HashSet<Enum>`.
            py_type = "set[" + enum_name + "]"
        elif enum_name:
            py_type = enum_name
        else:
            py_type = "str"
    else:
        py_type = type_anno(p)
        # Nullable pointer PROPERTIES lower to `Optional[bpy.types.X]` -> Rust
        # `Option<X>` getter / `Option<&X>`-style setter param, so a Python `None`
        # round-trips as `None` instead of a PyResult extraction error. RNA's
        # `is_never_none` marks the pointers that cannot be None (e.g.
        # `Scene.render`); those stay bare `T`. The wrap is property-only
        # (function args/returns keep `type_anno` as-is) and never applies to the
        # untyped `Any` fallback for omitted classes.
        if (
            p.get("type") == "pointer"
            and py_type.startswith("bpy.types.")
            and not p.get("is_never_none")
        ):
            py_type = "Optional[" + py_type + "]"
    # Fully-qualified name, mirroring the live path (`Module`/`Class`-rooted).
    return {
        "name": "bpy.types." + class_name + "." + p["identifier"],
        "py_type": py_type,
        "readonly": bool(p.get("is_readonly")),
    }


def param_ir(a):
    has_default = (a.get("default_str", "") not in ("", "None")) or not bool(
        a.get("is_required")
    )
    return {
        "name": a["identifier"],
        "kind": "PositionalOrKeyword",
        "annotation": type_anno(a),
        "has_default": has_default,
    }


def func_ir(class_name, f):
    is_class = bool(f.get("is_classmethod"))
    params = []
    if not is_class:
        # Instance method: prepend an explicit `self` so the engine's shared
        # post-extraction finalize strips it exactly like the live path does.
        params.append(
            {
                "name": "self",
                "kind": "PositionalOrKeyword",
                "annotation": "",
                "has_default": False,
            }
        )
    params.extend(param_ir(a) for a in f.get("args", []))

    rets = f.get("returns", []) or []
    if not rets:
        return_type = "None"
    elif len(rets) == 1:
        return_type = type_anno(rets[0])
    else:
        return_type = "tuple[" + ", ".join(type_anno(r) for r in rets) + "]"

    return {
        "name": "bpy.types." + class_name + "." + f["identifier"],
        "kind": {"Method": {"method_type": "Class" if is_class else "Instance"}},
        "params": params,
        "return_type": return_type,
    }


def ancestor_ids(name, key):
    ids = set()
    for base in types.get(name, {}).get("bases", []):
        for item in types.get(base, {}).get(key, []):
            ids.add(item.get("identifier"))
    return ids


# ---- classes (DIRECT-only props/methods; base_classes carried for later) ----
classes = []
for name, info in types.items():
    anc_p = ancestor_ids(name, "properties")
    anc_f = ancestor_ids(name, "functions")
    direct_props = [
        p for p in info.get("properties", []) if p["identifier"] not in anc_p
    ]
    direct_funcs = [
        f for f in info.get("functions", []) if f.get("identifier") not in anc_f
    ]
    classes.append(
        {
            "name": "bpy.types." + name,
            # Re-filter bases through the survivors: a base dropped by the keep-set
            # above must not appear as a dangling supertrait (fatal validation).
            "base_classes": [
                "bpy.types." + b for b in info.get("bases", []) if b in known
            ],
            "properties": [prop_ir(name, p) for p in direct_props],
            "methods": [func_ir(name, f) for f in direct_funcs],
        }
    )

# ---- operators: INTENTIONALLY NOT EMITTED (blocklisted) ----
# The `blr` hand-layer never touches the generated `bpy.ops.*` bindings: it invokes
# every operator dynamically through `bpy.ops_call` (a getattr chain on the live
# `bpy.ops` handle) plus the `operator_config!` keyword-dict builder. That indirection
# is deliberate — pyo3_bindgen emits operators as all-positional, every-argument-
# required functions (Python fills no defaults), which are unusable for the sparse,
# builder-style operator calls this crate performs. See `crates/blr/src/bpy/mod.rs`.
#
# So the entire `bpy.ops` tree (77 categories, ~2491 operator functions) is dead
# weight in the generated artifact. Omitting it here drops it from `generated/blr.rs`
# with zero downstream impact (operators carry no type references that any kept class
# depends on). This is the single largest never-used surface in the bindings.
n_ops_dropped = len(ops)

# ---- module-attribute anchors: bpy.data / bpy.context -> class newtypes ----
module_props = []
for attr, target in (("data", "BlendData"), ("context", "Context")):
    if target in known:
        module_props.append(
            {
                "name": "bpy." + attr,
                "py_type": "bpy.types." + target,
                "readonly": True,
            }
        )

# ---- assemble the generic SchemaIr ----
schema_ir = {
    "modules": [
        {
            "name": "bpy",
            "is_package": True,
            "docstring": "Generated bindings for Blender's bpy (pinned RNA schema).",
            "properties": module_props,
            "submodules": [
                {
                    "name": "bpy.types",
                    "is_package": True,
                    "classes": classes,
                    "enums": list(enums.values()),
                },
            ],
        }
    ]
}

# Versioned envelope (wire shape v1). Envelope documents reject unknown fields
# outside `extensions`, so this also keeps the emitted IR honest against the
# generator's checked-in `schemas/schema_ir.v1.json`. Transport-only: the
# envelope never changes the emitted Rust bytes.
json.dump({"schema_version": 1, "schema": schema_ir}, open(out_path, "w"))

n_props = sum(len(c["properties"]) for c in classes)
n_methods = sum(len(c["methods"]) for c in classes)
print(
    "wrote %s (%.1f MB)" % (out_path, os.path.getsize(out_path) / 1e6),
    "\n  classes:",
    len(classes),
    "| direct props:",
    n_props,
    "| direct methods:",
    n_methods,
    "| enums:",
    len(enums),
    "| operators dropped (blocklisted):",
    n_ops_dropped,
    "| module anchors:",
    len(module_props),
)
