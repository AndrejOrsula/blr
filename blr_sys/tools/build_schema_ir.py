#!/usr/bin/env python3
"""blr RNA -> generic pyo3_bindgen ``SchemaIr`` provider (the Blender->generic
translation; lives in blr per D9).

``rna_5_2.json`` (Blender-specific) -> a GENERIC ``SchemaIr`` JSON
(``{"modules": [...]}``) consumed by the pyo3_bindgen CR1 external schema-source
seam (``Codegen::modules_from_ir`` / CLI ``--ir``).

The emitted IR is 100% generic: only modules / classes / enums / functions /
properties with **Python-style annotation strings**. No Blender/RNA vocabulary
appears in the pyo3_bindgen-facing JSON (the ``bpy`` / ``bpy.types`` / ``bpy.ops``
names are ordinary dotted Python module paths, exactly like any other binding
target). The RNA->IR translation is the blr-side provider; pyo3_bindgen never
sees RNA.

Layout emitted:
  bpy                      (package; module-level `data`/`context` anchor getters)
   ├── bpy.types           (package; one class newtype per RNA type + enums)
   └── bpy.ops             (package)
        └── bpy.ops.<mod>  (package; one free function per operator)

Class properties/methods are DIRECT-only (inherited members are filtered out via
the RNA `.bases` chain) and `base_classes` is carried for the later supertrait
work; until supertraits are emitted each newtype exposes its own direct API.

Usage: build_schema_ir.py [rna_5_2.json] [schema_ir.json]
"""
import json
import os
import sys
import collections

SCHEMA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "schema")
src_path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(SCHEMA, "rna_5_2.json")
out_path = sys.argv[2] if len(sys.argv) > 2 else os.path.join(SCHEMA, "schema_ir.json")

src = json.load(open(src_path))
types = src["types"]
ops = src["operators"]
known = set(types.keys())

# RNA scalar -> Python-style annotation token (CR1; CR7 will add fixed arrays).
SCALAR = {"float": "float", "int": "int", "boolean": "bool", "string": "str"}

# Collected generic enums, keyed by their dotted name (deduped).
enums = {}


def sanitize_variant(py_name):
    """Mirror pyo3_bindgen's `sanitize_variant_ident` so we can dedup colliding
    enum variants *before* emission (CR1's enum builder rejects collisions)."""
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
        # CR5: a homogeneous RNA collection (implements __len__/__iter__/__getitem__)
        # binds to the generic `PyCollection<Element>` ergonomic wrapper via the
        # `Collection[...]` annotation. Only emitted when the element type is known;
        # otherwise fall back to the plain `list[Any]` (array/untyped fallback).
        if ft and ft in known:
            return "Collection[bpy.types." + ft + "]"
        return "list[Any]"
    if t == "enum":
        # Enum-typed *parameters/returns* fall back to plain strings; only class
        # *properties* are wired to generated enum newtypes (see `register_enum`).
        return "str"
    if t in ("float", "int", "boolean"):
        base = SCALAR[t]
        if p.get("is_array"):
            # CR7: fixed-shape numeric array -> `Array[<elem>; d1, d2, ...]` (lowers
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
    seen = set()
    variants = []
    for item in items:
        py_name = item[0] if isinstance(item, (list, tuple)) else item
        ident = sanitize_variant(py_name)
        if not ident or ident in seen:
            continue  # drop empties / collisions (CR6 will disambiguate properly)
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
        },
    )
    return enum_name


def prop_ir(class_name, p):
    if p.get("type") == "enum":
        enum_name = register_enum(class_name, p)
        if enum_name and p.get("is_enum_flag"):
            # CR6 (flag enums as set): a flag enum is a Python `set` of members. The
            # enum itself is still generated normally (variants + str round-trip);
            # the property binds to a `set[<EnumName>]` -> Rust `HashSet<Enum>`.
            py_type = "set[" + enum_name + "]"
        elif enum_name:
            py_type = enum_name
        else:
            py_type = "str"
    else:
        py_type = type_anno(p)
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
    direct_props = [p for p in info.get("properties", []) if p["identifier"] not in anc_p]
    direct_funcs = [
        f for f in info.get("functions", []) if f.get("identifier") not in anc_f
    ]
    classes.append(
        {
            "name": "bpy.types." + name,
            "base_classes": ["bpy.types." + b for b in info.get("bases", [])],
            "properties": [prop_ir(name, p) for p in direct_props],
            "methods": [func_ir(name, f) for f in direct_funcs],
        }
    )

# ---- operators: MODULE_OT_name -> bpy.ops.<module>.<name> ----
op_modules = collections.defaultdict(dict)  # module -> {name: FunctionIr}
for key, o in ops.items():
    mod, sep, nm = key.partition("_OT_")
    if sep:
        mod = mod.lower()
    else:
        mod, nm = o.get("module", "ops"), key
    op_modules[mod].setdefault(
        nm,
        {
            "name": "bpy.ops." + mod + "." + nm,
            "kind": "Function",
            "params": [param_ir(a) for a in o.get("args", [])],
            "return_type": "Any",
        },
    )

ops_submodules = [
    {
        "name": "bpy.ops." + mod,
        "is_package": True,
        "functions": list(funcs.values()),
    }
    for mod, funcs in sorted(op_modules.items())
]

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
                {
                    "name": "bpy.ops",
                    "is_package": True,
                    "submodules": ops_submodules,
                },
            ],
        }
    ]
}

json.dump(schema_ir, open(out_path, "w"))

n_props = sum(len(c["properties"]) for c in classes)
n_methods = sum(len(c["methods"]) for c in classes)
n_ops = sum(len(m["functions"]) for m in ops_submodules)
print(
    "wrote %s (%.1f MB)" % (out_path, os.path.getsize(out_path) / 1e6),
    "\n  classes:", len(classes),
    "| direct props:", n_props,
    "| direct methods:", n_methods,
    "| enums:", len(enums),
    "| op-modules:", len(ops_submodules),
    "| operators:", n_ops,
    "| module anchors:", len(module_props),
)
