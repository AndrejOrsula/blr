#!/usr/bin/env python3
"""Reproduce Blender 5.2's recursive document-load crash without blr.

Run in a fresh process using the pinned image's PYO3_PYTHON. A factory load from
a persistent load_post handler returns from the nested call, then crashes before
the outer call returns (observed exit 139). Recursive raw document loading is
outside the safe facade contract; this probe is not part of the passing suite.
"""

import bpy

print("Blender", bpy.app.version_string, flush=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
attempted = False


@bpy.app.handlers.persistent
def nested_load(_filepath):
    global attempted
    if attempted:
        return
    attempted = True
    print("nested load entered", flush=True)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    print("nested load returned", flush=True)


bpy.app.handlers.load_post.append(nested_load)
bpy.ops.wm.read_factory_settings(use_empty=True)
print("outer load returned", flush=True)
