#!/usr/bin/env python3
"""Reproduce Blender 5.2's crash when a library load's import handler replaces the document.

Run in a fresh process using the pinned image's PYO3_PYTHON, repeatedly: Blender runs
blend_import_post handlers inside `bpy.data.libraries.load(...).__exit__`, and a handler that
reads the home file there frees the document the load is still finishing. On Blender 5.2.2 about
1 run in 100 crashes (observed exit 139 or 134), sometimes after `load returned`; the other runs
exit 0. Replacing the document from an import handler is outside the safe facade contract; this
probe is not part of the passing suite.
"""

import os
import tempfile

import bpy

print("Blender", bpy.app.version_string, flush=True)
directory = tempfile.mkdtemp()
source = os.path.join(directory, "source.blend")
bpy.ops.wm.read_factory_settings(use_empty=True)
mesh = bpy.data.meshes.new("Mesh")
bpy.context.scene.collection.objects.link(bpy.data.objects.new("ExitReplaced", mesh))
bpy.ops.wm.save_as_mainfile(filepath=source)
bpy.ops.wm.read_factory_settings(use_empty=True)


def reload_home(*_args):
    bpy.ops.wm.read_homefile(use_empty=True)


bpy.app.handlers.blend_import_post.append(reload_home)
with bpy.data.libraries.load(source) as (_data_from, data_to):
    data_to.objects = ["ExitReplaced"]
print("load returned", flush=True)
