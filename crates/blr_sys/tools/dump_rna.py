#!/usr/bin/env python3
"""Bet 1 deliverable: dump Blender's full RNA schema via _rna_info.BuildRNAInfo().

Proves the load-bearing claim: the RNA introspection path yields RICH typed schema
(inheritance chains, typed pointer/collection targets via fixed_type, enum variants,
subtypes, ranges, flags) — strictly richer than api_dump()'s lossy JSON — and is
headless-capable from a bpy module. Emits JSON + scale counts to drive blr_sys codegen.

Run with the python that bpy was BUILT against (the bundled lib/.../python).
"""
import json
import os
import sys
import time

out_path = sys.argv[1] if len(sys.argv) > 1 else "rna_dump.json"
t0 = time.time()

try:
    import bpy
except Exception as e:  # noqa
    print("FATAL: import bpy failed:", repr(e))
    raise

# _rna_info lives in scripts/modules; bpy normally puts it on sys.path. Fallbacks:
try:
    import _rna_info
except ImportError:
    try:
        import bpy.utils

        for p in bpy.utils.script_paths(subdir="modules"):
            if p not in sys.path:
                sys.path.append(p)
    except Exception:
        pass
    sys.path.append("/ext/blender-v5.2/scripts/modules")
    import _rna_info

print("bpy:", bpy.app.version_string, "| building RNA info ...")
structs, funcs, ops, _ = _rna_info.BuildRNAInfo()


def required_attr(obj, name, owner):
    try:
        return getattr(obj, name)
    except Exception as exc:
        raise RuntimeError(
            "%s is missing required field %s: %r" % (owner, name, exc)
        ) from exc


def open_json_output(path):
    """Open an output without following a replacement symlink."""
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC
    nofollow = getattr(os, "O_NOFOLLOW", 0)
    if nofollow:
        fd = os.open(path, flags | nofollow, 0o600)
        return os.fdopen(fd, "w", encoding="utf-8")
    if os.path.islink(path):
        raise RuntimeError("refusing to write JSON output through a symlink: %s" % path)
    return open(path, "w", encoding="utf-8")


def required_str(obj, name, owner, allow_empty=False):
    value = required_attr(obj, name, owner)
    if not isinstance(value, str) or (not allow_empty and not value):
        label = "string" if allow_empty else "non-empty string"
        raise TypeError("%s.%s must be a %s, got %r" % (owner, name, label, value))
    return value


def required_bool(obj, name, owner):
    value = required_attr(obj, name, owner)
    if not isinstance(value, bool):
        raise TypeError("%s.%s must be bool, got %r" % (owner, name, value))
    return value


def required_int(obj, name, owner):
    value = required_attr(obj, name, owner)
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise TypeError(
            "%s.%s must be a non-negative integer, got %r" % (owner, name, value)
        )
    return value


def required_sequence(obj, name, owner):
    value = required_attr(obj, name, owner)
    if not isinstance(value, (list, tuple)):
        raise TypeError(
            "%s.%s must be a list or tuple, got %r"
            % (owner, name, type(value).__name__)
        )
    return value


def optional_identifier(obj, name, owner):
    value = required_attr(obj, name, owner)
    if value is None:
        return None
    return required_str(value, "identifier", "%s.%s" % (owner, name))


def base_chain(s):
    chain, seen = [], set()
    b = required_attr(s, "base", "RNA type")
    while b is not None:
        if id(b) in seen:
            raise ValueError("RNA inheritance cycle detected")
        seen.add(id(b))
        chain.append(required_str(b, "identifier", "RNA base type"))
        b = required_attr(b, "base", "RNA base type")
    return chain


def prop_dump(p):
    owner = "RNA property"
    prop_type = required_str(p, "type", owner)
    if prop_type not in {
        "boolean",
        "float",
        "int",
        "enum",
        "pointer",
        "collection",
        "string",
    }:
        raise ValueError(
            "RNA property type %r is not supported by the SchemaIr provider" % prop_type
        )
    dimensions = required_sequence(p, "array_dimensions", owner)
    if any(
        isinstance(dimension, bool) or not isinstance(dimension, int) or dimension < 0
        for dimension in dimensions
    ):
        raise TypeError(
            "RNA property.array_dimensions must contain non-negative integers"
        )
    d = {
        "identifier": required_str(p, "identifier", owner),
        "type": prop_type,
        "subtype": required_str(p, "subtype", owner, allow_empty=True),
        "is_array": required_bool(p, "is_array", owner),
        "array_length": required_int(p, "array_length", owner),
        "array_dimensions": list(dimensions),
        "is_readonly": required_bool(p, "is_readonly", owner),
        "is_required": required_bool(p, "is_required", owner),
        "is_never_none": required_bool(p, "is_never_none", owner),
        "is_argument_optional": required_bool(p, "is_argument_optional", owner),
        "default_str": required_str(p, "default_str", owner, allow_empty=True),
        "fixed_type": optional_identifier(p, "fixed_type", owner),
        "collection_srna": optional_identifier(p, "collection_type", owner),
    }
    if prop_type == "enum":
        d["is_enum_flag"] = required_bool(p, "is_enum_flag", owner)
        enum_items = []
        for item in required_sequence(p, "enum_items", owner):
            if not isinstance(item, (list, tuple)) or len(item) < 3:
                raise TypeError(
                    "RNA enum_items entries must contain identifier, name, and description"
                )
            if not all(isinstance(value, str) for value in item[:3]):
                raise TypeError(
                    "RNA enum_items identifier, name, and description must be strings"
                )
            enum_items.append(list(item[:3]))
        d["enum_items"] = enum_items
    return d


def func_dump(fn):  # InfoFunctionRNA: args + return_values (InfoPropertyRNA)
    owner = "RNA function"
    return {
        "identifier": required_str(fn, "identifier", owner),
        "is_classmethod": required_bool(fn, "is_classmethod", owner),
        "args": [prop_dump(p) for p in required_sequence(fn, "args", owner)],
        "returns": [
            prop_dump(p) for p in required_sequence(fn, "return_values", owner)
        ],
    }


types_out, prop_total, enum_props, typed_ptrs = {}, 0, 0, 0
func_total, func_arg_total = 0, 0
for _key, s in structs.items():
    identifier = required_str(s, "identifier", "RNA type")
    if identifier in types_out:
        raise ValueError("duplicate RNA type identifier %r" % identifier)
    try:
        plist = [prop_dump(p) for p in s.properties]
    except Exception as e:  # noqa
        # A missing property list changes the schema surface and must never be
        # laundered into a successful, incomplete dump. Build the whole result
        # in memory and abort before opening the output path.
        raise RuntimeError(
            "property introspection failed for RNA type %r: %r" % (_key, e)
        ) from e
    base = required_attr(s, "base", "RNA type")
    nested = required_attr(s, "nested", "RNA type")
    module_name = required_str(s, "module_name", "RNA type")
    functions = required_sequence(s, "functions", "RNA type")
    prop_total += len(plist)
    enum_props += sum(1 for p in plist if p["type"] == "enum")
    typed_ptrs += sum(1 for p in plist if p["fixed_type"])
    flist = [func_dump(fn) for fn in functions]
    func_total += len(flist)
    func_arg_total += sum(len(f["args"]) for f in flist)
    types_out[identifier] = {
        "module": module_name,
        "base": (
            required_str(base, "identifier", "RNA type base")
            if base is not None
            else None
        ),
        "bases": base_chain(s),
        "nested": (
            required_str(nested, "identifier", "RNA nested type")
            if nested is not None
            else None
        ),
        "n_functions": len(flist),
        "functions": flist,
        "properties": plist,
    }

ops_out = {}
op_arg_total = 0
for _key, o in ops.items():
    ident = getattr(o, "identifier", None) or ".".join(str(x) for x in _key)
    if not isinstance(ident, str) or not ident:
        raise TypeError("RNA operator identifier must be a non-empty string")
    if ident in ops_out:
        raise ValueError("duplicate RNA operator identifier %r" % ident)
    module_name = required_str(o, "module_name", "RNA operator")
    oargs = [prop_dump(p) for p in required_sequence(o, "args", "RNA operator")]
    op_arg_total += len(oargs)
    ops_out[ident] = {
        "module": module_name,
        "n_args": len(oargs),
        "args": oargs,
    }

try:
    top_level_func_total = len(funcs)
except TypeError as exc:
    raise TypeError("RNA function registry must have a length") from exc
if top_level_func_total != func_total:
    raise ValueError(
        "RNA function count diverges: BuildRNAInfo returned %d functions, "
        "but type records contain %d" % (top_level_func_total, func_total)
    )

# max inheritance depth + a few deepest chains (validates D4 supertrait feasibility)
depths = sorted(((len(v["bases"]), k) for k, v in types_out.items()), reverse=True)
result = {
    "blender_version": list(bpy.app.version),
    "blender_version_string": bpy.app.version_string,
    "counts": {
        "types": len(types_out),
        "operators": len(ops_out),
        "functions": top_level_func_total,
        "functions_on_types": func_total,
        "function_args_total": func_arg_total,
        "operator_args_total": op_arg_total,
        "properties_total": prop_total,
        "enum_properties": enum_props,
        "typed_pointer_props": typed_ptrs,
        "max_inheritance_depth": depths[0][0] if depths else 0,
    },
    "types": types_out,
    "operators": ops_out,
}

with open_json_output(out_path) as f:
    json.dump(result, f, indent=1)

c = result["counts"]
print("=== RNA DUMP OK (%.1fs) ===" % (time.time() - t0))
for k, v in c.items():
    print("  %-22s %s" % (k, v))
print("  deepest chains:", [(k, d) for d, k in depths[:5]])
obj = types_out.get("Object")
if obj:
    print("  Object.bases:", obj["bases"])
    sample = [
        (p["identifier"], p["fixed_type"]) for p in obj["properties"] if p["fixed_type"]
    ][:6]
    print("  Object typed-pointer props (sample):", sample)
print("  wrote:", out_path, "(%.1f MB)" % (os.path.getsize(out_path) / 1e6))
