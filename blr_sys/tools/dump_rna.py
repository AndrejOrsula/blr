#!/usr/bin/env python3
"""Bet 1 deliverable: dump Blender's full RNA schema via _rna_info.BuildRNAInfo().

Proves the load-bearing claim: the RNA introspection path yields RICH typed schema
(inheritance chains, typed pointer/collection targets via fixed_type, enum variants,
subtypes, ranges, flags) — strictly richer than api_dump()'s lossy JSON — and is
headless-capable from a bpy module. Emits JSON + scale counts to drive blr_sys codegen.

Run with the python that bpy was BUILT against (the bundled lib/.../python).
"""
import sys
import json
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
structs, funcs, ops, props = _rna_info.BuildRNAInfo()


def base_chain(s):
    chain, seen = [], set()
    b = getattr(s, "base", None)
    while b is not None and id(b) not in seen:
        seen.add(id(b))
        chain.append(b.identifier)
        b = getattr(b, "base", None)
    return chain


def prop_dump(p):
    d = {
        "identifier": p.identifier,
        "type": getattr(p, "type", None),
        "subtype": getattr(p, "subtype", "") or "",
        "is_array": bool(getattr(p, "is_array", False)),
        "array_length": getattr(p, "array_length", 0),
        "array_dimensions": list(getattr(p, "array_dimensions", []) or []),
        "is_readonly": bool(getattr(p, "is_readonly", False)),
        "is_required": bool(getattr(p, "is_required", False)),
        "is_never_none": bool(getattr(p, "is_never_none", False)),
        "is_argument_optional": bool(getattr(p, "is_argument_optional", False)),
    }
    dv = getattr(p, "default_str", "")
    d["default_str"] = dv if isinstance(dv, str) else str(dv)
    ft = getattr(p, "fixed_type", None)          # typed pointer/collection target
    d["fixed_type"] = ft.identifier if ft is not None else None
    ct = getattr(p, "collection_type", None)     # set => collection is keyed (has own srna)
    d["collection_srna"] = ct.identifier if ct is not None else None
    if getattr(p, "type", None) == "enum":
        d["is_enum_flag"] = bool(getattr(p, "is_enum_flag", False))
        d["enum_items"] = [[i[0], i[1], i[2]] for i in getattr(p, "enum_items", [])]
    return d


def func_dump(fn):                               # InfoFunctionRNA: args + return_values (InfoPropertyRNA)
    return {
        "identifier": getattr(fn, "identifier", None),
        "is_classmethod": bool(getattr(fn, "is_classmethod", False)),
        "args": [prop_dump(p) for p in getattr(fn, "args", [])],
        "returns": [prop_dump(p) for p in getattr(fn, "return_values", [])],
    }


types_out, prop_total, enum_props, typed_ptrs = {}, 0, 0, 0
func_total, func_arg_total = 0, 0
for _key, s in structs.items():
    try:
        plist = [prop_dump(p) for p in s.properties]
    except Exception as e:  # noqa
        print("  warn: props failed for", getattr(s, "identifier", _key), repr(e))
        plist = []
    prop_total += len(plist)
    enum_props += sum(1 for p in plist if p.get("type") == "enum")
    typed_ptrs += sum(1 for p in plist if p.get("fixed_type"))
    flist = [func_dump(fn) for fn in getattr(s, "functions", [])]
    func_total += len(flist)
    func_arg_total += sum(len(f["args"]) for f in flist)
    types_out[s.identifier] = {
        "module": getattr(s, "module_name", None),
        "base": s.base.identifier if getattr(s, "base", None) else None,
        "bases": base_chain(s),
        "nested": s.nested.identifier if getattr(s, "nested", None) else None,
        "n_functions": len(flist),
        "functions": flist,
        "properties": plist,
    }

ops_out = {}
op_arg_total = 0
for _key, o in ops.items():
    ident = getattr(o, "identifier", None) or ".".join(str(x) for x in _key)
    oargs = [prop_dump(p) for p in getattr(o, "args", [])]
    op_arg_total += len(oargs)
    ops_out[ident] = {"module": getattr(o, "module_name", None),
                      "n_args": len(oargs),
                      "args": oargs}

# max inheritance depth + a few deepest chains (validates D4 supertrait feasibility)
depths = sorted(((len(v["bases"]), k) for k, v in types_out.items()), reverse=True)
result = {
    "blender_version": list(bpy.app.version),
    "blender_version_string": bpy.app.version_string,
    "counts": {
        "types": len(types_out),
        "operators": len(ops_out),
        "functions": len(funcs),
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

with open(out_path, "w") as f:
    json.dump(result, f, indent=1)

c = result["counts"]
print("=== RNA DUMP OK (%.1fs) ===" % (time.time() - t0))
for k, v in c.items():
    print("  %-22s %s" % (k, v))
print("  deepest chains:", [(k, d) for d, k in depths[:5]])
obj = types_out.get("Object")
if obj:
    print("  Object.bases:", obj["bases"])
    sample = [(p["identifier"], p["fixed_type"]) for p in obj["properties"] if p.get("fixed_type")][:6]
    print("  Object typed-pointer props (sample):", sample)
import os
print("  wrote:", out_path, "(%.1f MB)" % (os.path.getsize(out_path) / 1e6))
