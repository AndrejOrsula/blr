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

The emitted surface is the audited reachability closure required by the hand-written layer and committed tests. The full input's ``bpy.ops`` tree and classes outside that closure are
deliberately omitted. The hand-written layer calls operators dynamically with keyword dictionaries.

Class properties/methods are direct-only (inherited members are filtered out via
the RNA `.bases` chain); ``base_classes`` drives the emitted trait-supertrait
inheritance hierarchy.

Usage: build_schema_ir.py [--allow-absent-used-types] [--reserved-output]
                          [rna_5_2.json] [schema_ir.json]
"""

import json
import os
import stat
import sys
import tempfile

SCHEMA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "schema")


def parse_args(argv):
    """Parse the provider paths and the explicit synthetic-schema test escape.

    The absent-used-types escape is intentionally an argument, not an environment
    variable: production callers cannot inherit it from their ambient process. The
    reserved-output mode is likewise explicit and is used only for a Rust-owned
    exclusive temporary file whose inode is checked after the child exits.
    """
    positional = []
    allow_absent = False
    reserved_output = False
    for argument in argv[1:]:
        if argument == "--allow-absent-used-types":
            if allow_absent:
                raise ValueError("--allow-absent-used-types may be supplied only once")
            allow_absent = True
        elif argument == "--reserved-output":
            if reserved_output:
                raise ValueError("--reserved-output may be supplied only once")
            reserved_output = True
        elif argument.startswith("-"):
            raise ValueError("unknown option %r" % argument)
        else:
            positional.append(argument)
    if len(positional) > 2:
        raise ValueError("expected at most an input and output path")
    src = positional[0] if positional else os.path.join(SCHEMA, "rna_5_2.json")
    out = (
        positional[1] if len(positional) > 1 else os.path.join(SCHEMA, "schema_ir.json")
    )
    return src, out, allow_absent, reserved_output


src_path, out_path, _allow_absent, _reserved_output = parse_args(sys.argv)


def _secure_open_flags():
    """Return the flags needed by the fail-closed file handoff policy."""
    nofollow = getattr(os, "O_NOFOLLOW", None)
    if nofollow in (None, 0):
        raise RuntimeError(
            "secure JSON I/O is unsupported on this platform: os.O_NOFOLLOW is unavailable"
        )
    return nofollow | getattr(os, "O_CLOEXEC", 0)


def open_json_input(path):
    """Open an input without following a replacement symlink."""
    fd = os.open(path, os.O_RDONLY | _secure_open_flags())
    try:
        return os.fdopen(fd, "r", encoding="utf-8")
    except Exception:
        os.close(fd)
        raise


def open_reserved_json_output(path):
    """Open an already reserved 0600 output without replacing its inode.

    The Rust generator and drift consumers deliberately reserve their IR path and
    verify its device/inode after the child exits. This explicit mode is therefore
    an in-place protocol, not the normal publication path. It still rejects a
    symlink and flushes the descriptor before returning to the caller.
    """
    try:
        fd = os.open(path, os.O_WRONLY | os.O_TRUNC | _secure_open_flags())
    except FileNotFoundError as error:
        raise RuntimeError(
            "reserved JSON output does not exist; use --reserved-output only with an exclusive reservation: %s"
            % path
        ) from error
    try:
        return os.fdopen(fd, "w", encoding="utf-8")
    except Exception:
        os.close(fd)
        raise


def _output_directory(path):
    absolute = os.path.abspath(os.fspath(path))
    directory = os.path.dirname(absolute) or os.curdir
    if os.path.realpath(directory) != directory:
        raise RuntimeError(
            "durable JSON output requires a canonical parent directory without symlink components: %s"
            % directory
        )
    if not os.path.isdir(directory):
        raise RuntimeError(
            "durable JSON output parent is not a directory: %s" % directory
        )
    return absolute, directory


def _open_sync_directory(directory):
    nofollow = _secure_open_flags()
    directory_flag = getattr(os, "O_DIRECTORY", None)
    if directory_flag in (None, 0):
        raise RuntimeError(
            "durable JSON output is unsupported on this platform: os.O_DIRECTORY is unavailable"
        )
    return os.open(directory, os.O_RDONLY | directory_flag | nofollow)


def _sync_directory(fd):
    os.fsync(fd)


def atomic_write_json(path, value):
    """Serialize JSON to a same-directory 0600 file, then publish atomically.

    The file is flushed and fsynced before ``os.replace``; the containing directory
    is fsynced afterward. Existing regular destinations stay intact until the
    replacement. Symlink destinations and symlinked parent paths are rejected.
    This protects against interruption and accidental replacement; a same-UID
    process that races after these checks remains outside the tooling guarantee.
    If the post-replacement directory fsync fails, the new bytes may already be
    installed but durable publication is unproven.
    """
    absolute, directory = _output_directory(path)
    directory_fd = _open_sync_directory(directory)
    target_mode = None
    if os.path.lexists(absolute):
        if os.path.islink(absolute):
            os.close(directory_fd)
            raise RuntimeError(
                "refusing to replace a symlink JSON output: %s" % absolute
            )
        if not os.path.isfile(absolute):
            os.close(directory_fd)
            raise RuntimeError("JSON output is not a regular file: %s" % absolute)
        try:
            target_mode = stat.S_IMODE(os.stat(absolute, follow_symlinks=False).st_mode)
        except OSError:
            os.close(directory_fd)
            raise

    temporary = None
    fd = None
    try:
        fd, temporary = tempfile.mkstemp(
            prefix=".%s-" % os.path.basename(absolute),
            dir=directory,
        )
        os.fchmod(fd, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as output:
            fd = None
            json.dump(value, output)
            output.flush()
            if target_mode is not None:
                os.fchmod(output.fileno(), target_mode)
            os.fsync(output.fileno())

        # A symlink appearing after the initial check is still rejected at the
        # publication boundary. The remaining same-UID check/replace race is an
        # explicitly documented trust boundary.
        if os.path.lexists(absolute) and os.path.islink(absolute):
            raise RuntimeError(
                "refusing to replace a symlink JSON output: %s" % absolute
            )
        os.replace(temporary, absolute)
        temporary = None
        _sync_directory(directory_fd)
    finally:
        if directory_fd is not None:
            os.close(directory_fd)
        if fd is not None:
            os.close(fd)
        if temporary is not None:
            try:
                os.unlink(temporary)
            except FileNotFoundError:
                pass


def no_duplicate_keys(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            raise ValueError("duplicate JSON key: %s" % key)
        value[key] = item
    return value


def required_string(value, label, allow_empty=False):
    if not isinstance(value, str) or (not allow_empty and not value):
        kind = "string" if allow_empty else "non-empty string"
        raise TypeError("%s must be a %s, got %r" % (label, kind, value))
    return value


def required_bool(value, label):
    if not isinstance(value, bool):
        raise TypeError("%s must be bool, got %r" % (label, value))
    return value


def required_integer(value, label):
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise TypeError("%s must be a non-negative integer, got %r" % (label, value))
    return value


def required_list(value, label):
    if not isinstance(value, list):
        raise TypeError("%s must be a list, got %r" % (label, type(value).__name__))
    return value


def required_nullable_string(value, label):
    if value is not None:
        required_string(value, label)
    return value


def exact_keys(value, required, label):
    if not isinstance(value, dict):
        raise TypeError("%s must be an object, got %r" % (label, type(value).__name__))
    actual = set(value)
    expected = set(required)
    missing = sorted(expected - actual)
    unknown = sorted(actual - expected)
    if missing or unknown:
        raise ValueError(
            "%s keys mismatch (missing=%r unknown=%r)" % (label, missing, unknown)
        )


PROPERTY_KEYS = {
    "identifier",
    "type",
    "subtype",
    "is_array",
    "array_length",
    "array_dimensions",
    "is_readonly",
    "is_required",
    "is_never_none",
    "is_argument_optional",
    "default_str",
    "fixed_type",
    "collection_srna",
}
SUPPORTED_PROPERTY_TYPES = {
    "boolean",
    "float",
    "int",
    "enum",
    "pointer",
    "collection",
    "string",
}


def validate_property(value, label):
    if not isinstance(value, dict):
        raise TypeError("%s must be an object, got %r" % (label, type(value).__name__))
    if "type" not in value:
        exact_keys(value, PROPERTY_KEYS, label)
    prop_type = required_string(value["type"], label + ".type")
    if prop_type not in SUPPORTED_PROPERTY_TYPES:
        raise ValueError(
            "%s.type %r is not supported by the SchemaIr provider" % (label, prop_type)
        )
    expected_keys = PROPERTY_KEYS | (
        {"is_enum_flag", "enum_items"} if prop_type == "enum" else set()
    )
    exact_keys(value, expected_keys, label)
    required_string(value["identifier"], label + ".identifier")
    required_string(value["subtype"], label + ".subtype", allow_empty=True)
    required_bool(value["is_array"], label + ".is_array")
    required_integer(value["array_length"], label + ".array_length")
    dimensions = required_list(value["array_dimensions"], label + ".array_dimensions")
    for index, dimension in enumerate(dimensions):
        required_integer(dimension, "%s.array_dimensions[%d]" % (label, index))
    for key in ("is_readonly", "is_required", "is_never_none", "is_argument_optional"):
        required_bool(value[key], label + "." + key)
    required_string(value["default_str"], label + ".default_str", allow_empty=True)
    required_nullable_string(value["fixed_type"], label + ".fixed_type")
    required_nullable_string(value["collection_srna"], label + ".collection_srna")
    if prop_type == "enum":
        required_bool(value["is_enum_flag"], label + ".is_enum_flag")
        for index, item in enumerate(
            required_list(value["enum_items"], label + ".enum_items")
        ):
            item_label = "%s.enum_items[%d]" % (label, index)
            if not isinstance(item, list) or len(item) < 3:
                raise TypeError(
                    "%s must contain identifier, name, and description" % item_label
                )
            for field, text in enumerate(item[:3]):
                required_string(text, "%s[%d]" % (item_label, field), allow_empty=True)


def validate_function(value, label):
    exact_keys(value, {"identifier", "is_classmethod", "args", "returns"}, label)
    required_string(value["identifier"], label + ".identifier")
    required_bool(value["is_classmethod"], label + ".is_classmethod")
    for index, argument in enumerate(required_list(value["args"], label + ".args")):
        validate_property(argument, "%s.args[%d]" % (label, index))
    for index, returned in enumerate(
        required_list(value["returns"], label + ".returns")
    ):
        validate_property(returned, "%s.returns[%d]" % (label, index))


def validate_type(name, value):
    label = "types[%r]" % name
    exact_keys(
        value,
        {"module", "base", "bases", "nested", "n_functions", "functions", "properties"},
        label,
    )
    required_string(value["module"], label + ".module")
    required_nullable_string(value["base"], label + ".base")
    for index, base in enumerate(required_list(value["bases"], label + ".bases")):
        required_string(base, "%s.bases[%d]" % (label, index))
    required_nullable_string(value["nested"], label + ".nested")
    functions = required_list(value["functions"], label + ".functions")
    if required_integer(value["n_functions"], label + ".n_functions") != len(functions):
        raise ValueError("%s.n_functions does not match the function list" % label)
    for index, function in enumerate(functions):
        validate_function(function, "%s.functions[%d]" % (label, index))
    properties = required_list(value["properties"], label + ".properties")
    for index, prop in enumerate(properties):
        validate_property(prop, "%s.properties[%d]" % (label, index))


def validate_operator(name, value):
    label = "operators[%r]" % name
    exact_keys(value, {"module", "n_args", "args"}, label)
    required_string(value["module"], label + ".module")
    args = required_list(value["args"], label + ".args")
    if required_integer(value["n_args"], label + ".n_args") != len(args):
        raise ValueError("%s.n_args does not match the argument list" % label)
    for index, argument in enumerate(args):
        validate_property(argument, "%s.args[%d]" % (label, index))


SCHEMA_KEYS = {
    "blender_version",
    "blender_version_string",
    "counts",
    "types",
    "operators",
}
COUNT_KEYS = {
    "types",
    "operators",
    "functions",
    "functions_on_types",
    "function_args_total",
    "operator_args_total",
    "properties_total",
    "enum_properties",
    "typed_pointer_props",
    "max_inheritance_depth",
}


def validate_schema_metadata(document, types, operators):
    """Validate the complete RNA envelope and recompute every declared count."""
    exact_keys(document, SCHEMA_KEYS, "RNA schema")
    version = required_list(document["blender_version"], "RNA schema.blender_version")
    if len(version) != 3:
        raise ValueError(
            "RNA schema.blender_version must contain exactly three integers"
        )
    for index, component in enumerate(version):
        required_integer(component, "RNA schema.blender_version[%d]" % index)
    version_string = required_string(
        document["blender_version_string"], "RNA schema.blender_version_string"
    )
    version_text = ".".join(str(component) for component in version)
    if version_string != version_text and not version_string.startswith(
        version_text + " "
    ):
        raise ValueError(
            "RNA schema.blender_version_string %r does not match blender_version %s"
            % (version_string, version_text)
        )

    declared = document["counts"]
    exact_keys(declared, COUNT_KEYS, "RNA schema.counts")
    functions_on_types = sum(len(info["functions"]) for info in types.values())
    function_args_total = sum(
        len(function["args"])
        for info in types.values()
        for function in info["functions"]
    )
    properties_total = sum(len(info["properties"]) for info in types.values())
    enum_properties = sum(
        1
        for info in types.values()
        for prop in info["properties"]
        if prop["type"] == "enum"
    )
    typed_pointer_props = sum(
        1
        for info in types.values()
        for prop in info["properties"]
        if prop["fixed_type"]
    )
    operator_args_total = sum(len(operator["args"]) for operator in operators.values())
    computed = {
        "types": len(types),
        "operators": len(operators),
        # BuildRNAInfo serializes type functions as both function totals. Keep
        # the two fields bound together so a partial or divergent dump fails.
        "functions": functions_on_types,
        "functions_on_types": functions_on_types,
        "function_args_total": function_args_total,
        "operator_args_total": operator_args_total,
        "properties_total": properties_total,
        "enum_properties": enum_properties,
        "typed_pointer_props": typed_pointer_props,
        "max_inheritance_depth": max(
            (len(info["bases"]) for info in types.values()), default=0
        ),
    }
    for key, value in declared.items():
        required_integer(value, "RNA schema.counts." + key)
    for key, value in computed.items():
        if declared[key] != value:
            raise ValueError(
                "RNA schema.counts.%s declares %r, recomputed %r"
                % (key, declared[key], value)
            )


def validate_base_references(types):
    """Reject every dangling or internally inconsistent inheritance reference."""
    known = set(types)
    for name, info in types.items():
        base = info["base"]
        bases = info["bases"]
        references = ([base] if base is not None else []) + bases
        unknown = sorted(
            reference for reference in references if reference not in known
        )
        if unknown:
            raise ValueError(
                "types[%r] has unknown base reference(s): %s"
                % (name, ", ".join(repr(reference) for reference in unknown))
            )
        if len(bases) != len(set(bases)):
            raise ValueError(
                "types[%r].bases contains duplicate ancestor references" % name
            )
        if name in bases:
            raise ValueError("types[%r].bases contains the type itself" % name)
        if (base is None) != (not bases):
            raise ValueError(
                "types[%r] has inconsistent base and bases fields (base=%r bases=%r)"
                % (name, base, bases)
            )
        if bases and base != bases[0]:
            raise ValueError(
                "types[%r].base %r does not match first ancestor %r"
                % (name, base, bases[0])
            )
        chain = []
        seen = {name}
        cursor = base
        while cursor is not None:
            if cursor in seen:
                raise ValueError("types[%r] has an inheritance cycle" % name)
            seen.add(cursor)
            chain.append(cursor)
            cursor = types[cursor]["base"]
        if chain != bases:
            raise ValueError(
                "types[%r].bases does not match the serialized base chain "
                "(declared=%r recomputed=%r)" % (name, bases, chain)
            )


def validate_type_references(types, operators, declared_type_names):
    """Reject dangling RNA type references before reducing the emitted surface.

    ``fixed_type``, ``collection_srna``, and ``nested`` contain RNA identifiers,
    not generated-surface identifiers.  Validate them against the complete set
    declared by the dump: a valid target may be omitted from the reduced binding
    surface later, but an unknown target must never be laundered into ``Any``.
    The pinned dump contains no external or builtin targets for these fields, so
    there is intentionally no broad exception set.
    """

    def check(value, field, label):
        target = value[field]
        if target is not None and target not in declared_type_names:
            raise ValueError(
                "%s.%s references unknown RNA type %r" % (label, field, target)
            )

    for name, info in types.items():
        type_label = "types[%r]" % name
        check(info, "nested", type_label)
        for index, prop in enumerate(info["properties"]):
            prop_label = "%s.properties[%d]" % (type_label, index)
            check(prop, "fixed_type", prop_label)
            check(prop, "collection_srna", prop_label)
        for function_index, function in enumerate(info["functions"]):
            function_label = "%s.functions[%d]" % (type_label, function_index)
            for arg_index, argument in enumerate(function["args"]):
                arg_label = "%s.args[%d]" % (function_label, arg_index)
                check(argument, "fixed_type", arg_label)
                check(argument, "collection_srna", arg_label)
            for return_index, returned in enumerate(function["returns"]):
                return_label = "%s.returns[%d]" % (function_label, return_index)
                check(returned, "fixed_type", return_label)
                check(returned, "collection_srna", return_label)

    for name, operator in operators.items():
        operator_label = "operators[%r]" % name
        for index, argument in enumerate(operator["args"]):
            arg_label = "%s.args[%d]" % (operator_label, index)
            check(argument, "fixed_type", arg_label)
            check(argument, "collection_srna", arg_label)


with open_json_input(src_path) as source_file:
    src = json.load(source_file, object_pairs_hook=no_duplicate_keys)
if not isinstance(src, dict):
    raise TypeError("RNA schema must be an object")
exact_keys(src, SCHEMA_KEYS, "RNA schema")
if not isinstance(src["types"], dict) or not isinstance(src["operators"], dict):
    raise TypeError("RNA schema types and operators must be objects")
# JSON objects are unordered. Canonicalise both maps by key so every list derived from them
# (classes, enums and the validation order) is independent of the dump's key order; arrays such
# as properties, functions, bases and enum items keep their source order.
types = dict(sorted(src["types"].items()))
ops = dict(sorted(src["operators"].items()))
for name, info in types.items():
    required_string(name, "type name")
    validate_type(name, info)
for name, info in ops.items():
    required_string(name, "operator name")
    validate_operator(name, info)
declared_type_names = frozenset(types)
known = set(declared_type_names)
validate_schema_metadata(src, types, ops)
validate_base_references(types)
validate_type_references(types, ops, declared_type_names)

# ---------------------------------------------------------------------------
# Surface reduction (blocklist by omission): emit only the `bpy.types` classes required by
# the `blr` hand layer and the committed `blr`/`blr_sys` tests; drop everything else.
#
# WHY: the pinned RNA schema defines ~1865 classes, the vast majority of which
# `blr` and its committed tests never touch -- whole editor / UI / theme / VSE / grease-
# pencil / motion-tracking subsystems and the enormous node catalog. Emitting them all
# bloats `generated/blr.rs` with dead surface. `blr` reaches a datablock either by NAMING
# its type (constructing it, `.extract()`-ing into it, or calling a typed method on it)
# or DYNAMICALLY (getattr + `call_method` on a live handle, then extracting into a named
# element type -- e.g. `bpy.data.images.new(...).extract::<Image>()`). Dynamic access
# does not depend on a generated binding for the *container*, so the set of classes worth
# emitting is exactly: the types named by the hand layer or committed tests, plus their
# ancestors (so inherited methods stay in each newtype's supertrait chain).
#
# WHY IT STAYS SOUND: pyo3_bindgen degrades every *reference* to an omitted type to
# an untyped `Py<PyAny>` -- property/parameter/return refs are gated by `known`
# below (they become `Any`/`list[Any]`), and the engine's own resolver falls back to
# `PyAny` for anything not in scope. So no dangling type is ever emitted. The one
# hard rule is base classes: a dangling *base* is a fatal `validate_class_bases`
# error, so we keep the full ancestor closure and re-filter `base_classes` through
# the survivors in the class loop below. Correctness is then verified by compiling the
# reduced surface with the committed `blr` and `blr_sys` tests (`cargo test -p blr --tests`
# and `cargo test -p blr_sys --tests`) and by the live bpy test suite. If blr starts using
# a new type, add it to USED_TYPES and regenerate.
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
# because the pinned Blender 5.2.2 schema satisfies every audited entry; do not add
# to it without recording the reason.
USED_TYPES_ABSENCE_ALLOWLIST = set()

# --allow-absent-used-types downgrades the absence hard-error to the legacy warning.
# It exists ONLY for test harnesses that feed this provider a tiny synthetic schema
# in which the real USED_TYPES are absent by construction (the
# `enum_variant_mirror_matches_generator` gate in
# crates/blr_sys/tests/generated_drift.rs). Production, drift-gate, and
# regeneration invocations must never pass it; the default is strict.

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
            "--allow-absent-used-types; synthetic-schema harnesses "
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
            "harnesses driving a synthetic schema may pass "
            "--allow-absent-used-types instead." % (len(_fatal), ", ".join(_fatal)),
            file=sys.stderr,
        )
        sys.exit(1)

# Keep the used types plus their transitive ancestors (`bases` is already the full
# ancestor closure per RNA), then restrict `types`/`known` to the survivors.
keep = set(USED_TYPES)
for _name in USED_TYPES:
    if _name in types:
        keep.update(types[_name]["bases"])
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

    This intentionally mirrors the pinned generator's ASCII behavior only. The
    pinned Blender schema contains no non-ASCII members. A future non-ASCII member
    is rejected instead of silently producing a different Rust identifier; a
    reserved `self` spelling is handled explicitly because the pinned generator
    maps it to `VSelf`. See pyo3_bindgen `syntax::naming::enum_variant_ident`."""
    if not py_name.isascii():
        raise ValueError(
            "enum member %r is outside the ASCII naming mirror; update the provider "
            "with pinned-generator parity before accepting it" % py_name
        )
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
    value = "".join(out)
    return "VSelf" if value == "Self" else value


def type_anno(p):
    """RNA property/arg -> generic Python-style annotation string."""
    t = p["type"]
    ft = p["fixed_type"]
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
        if p["is_array"]:
            # Fixed-shape numeric array -> `Array[<elem>; d1, d2, ...]` (lowers
            # to a Rust `[T; N]` / `[[T; N]; M]`). RNA pads `array_dimensions` with
            # trailing zeros (e.g. (3,0,0)=vec3, (4,4,0)=mat4); strip them. A dynamic
            # array (is_array but no concrete dims, e.g. Image.pixels with
            # array_length 0) keeps `list[<elem>]` -> Vec.
            dims = [d for d in p["array_dimensions"] if d]
            if dims:
                return "Array[" + base + "; " + ", ".join(str(d) for d in dims) + "]"
            return "list[" + base + "]"
        return base
    if t == "string":
        return "list[str]" if p["is_array"] else "str"
    return "Any"


def register_enum(class_name, prop):
    """Build (and memoize) a generic enum for an enum-typed property. Returns the
    enum's dotted name if it has >=1 usable variant, else None (-> plain string)."""
    items = prop["enum_items"]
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
            "is_flag": prop["is_enum_flag"],
            "is_open": False,
            # RNA enum properties hold the member STRING (`obj.rotation_mode == 'XYZ'`);
            # no importable Python enum class exists behind them, so every enum mirrors
            # string-backed. Flag enums additionally sign off `plain_mirror`: the typed
            # `HashSet<Enum>` set-property lowering already carries the set semantics, so
            # a plain mirror enum is the correct ELEMENT type under strict validation.
            # This provider stamps both per-enum fields itself, so blr's generation passes
            # neither document-wide `--enum-string-backed` nor `--lenient-ir`; the generator
            # CLI still supports both and ORs them with these fields (pyo3_bindgen
            # docs/EXTERNAL_IR_LOWERING_CONTRACT.md, "Per-enum string-backing").
            "string_backed": True,
            **({"plain_mirror": True} if prop["is_enum_flag"] else {}),
        },
    )
    return enum_name


def prop_ir(class_name, p):
    if p["type"] == "enum":
        enum_name = register_enum(class_name, p)
        if enum_name and p["is_enum_flag"]:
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
            p["type"] == "pointer"
            and py_type.startswith("bpy.types.")
            and not p["is_never_none"]
        ):
            py_type = "Optional[" + py_type + "]"
    # Fully-qualified name, mirroring the live path (`Module`/`Class`-rooted).
    return {
        "name": "bpy.types." + class_name + "." + p["identifier"],
        "py_type": py_type,
        "readonly": p["is_readonly"],
    }


def param_ir(a):
    has_default = (a["default_str"] not in ("", "None")) or not a["is_required"]
    return {
        "name": a["identifier"],
        "kind": "PositionalOrKeyword",
        "annotation": type_anno(a),
        "has_default": has_default,
    }


def func_ir(class_name, f):
    is_class = f["is_classmethod"]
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
    params.extend(param_ir(a) for a in f["args"])

    rets = f["returns"]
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
    for base in types[name]["bases"]:
        for item in types[base][key]:
            ids.add(item["identifier"])
    return ids


# ---- classes (DIRECT-only props/methods; base_classes carried for later) ----
classes = []
for name, info in types.items():
    anc_p = ancestor_ids(name, "properties")
    anc_f = ancestor_ids(name, "functions")
    direct_props = [p for p in info["properties"] if p["identifier"] not in anc_p]
    direct_funcs = [f for f in info["functions"] if f["identifier"] not in anc_f]
    classes.append(
        {
            "name": "bpy.types." + name,
            # All base references were validated before reduction, and the keep-set
            # includes every ancestor. Direct indexing keeps a broken closure fatal.
            "base_classes": ["bpy.types." + b for b in info["bases"]],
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
if _reserved_output:
    with open_reserved_json_output(out_path) as output:
        json.dump({"schema_version": 1, "schema": schema_ir}, output)
        output.flush()
        os.fsync(output.fileno())
else:
    atomic_write_json(out_path, {"schema_version": 1, "schema": schema_ir})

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
