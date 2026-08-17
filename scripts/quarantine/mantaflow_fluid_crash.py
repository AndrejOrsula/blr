#!/usr/bin/env python3
"""Minimal upstream reproduction for the `physics_fluid` live-suite quarantine.

Pure `bpy`, no blr code involved: create a Fluid DOMAIN modifier and force one
depsgraph evaluation. On Blender 5.2 (tag v5.2.0, the pinned schema/runtime) the
bundled mantaflow Python binding is broken — domain initialisation raises
``AttributeError: 'LevelsetGrid' object has no attribute 'setConst'`` inside
Blender's own ``manta_set_domain``/fluid cache path and the embedding process
hard-crashes (segfault, exit 139) instead of propagating a Python error.

Run it ONLY under the repository's Docker bpy image (the interpreter and module
layout come from the image; see the top-level Dockerfile):

    "$PYO3_PYTHON" scripts/quarantine/mantaflow_fluid_crash.py

Expected on Blender 5.2: the process DIES during evaluation (nonzero exit,
typically 139) — that crash is the quarantine rationale for
``crates/blr/tests/physics_fluid.rs`` in ``scripts/live_quarantine.txt``.
If this script instead prints ``SURVIVED``, the upstream bug is fixed: remove the
``physics_fluid`` quarantine entry and delete this reproduction.
"""

import sys

import bpy

# Deterministic minimal scene: factory-empty file, one cube as the fluid domain.
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.mesh.primitive_cube_add(size=2.0)
domain = bpy.context.active_object

# Fluid DOMAIN settings mirroring the quarantined blr test's spec
# (FluidDomainSpec: resolution_max=48, use_noise=True) — pure bpy RNA writes.
modifier = domain.modifiers.new(name="Fluid", type="FLUID")
modifier.fluid_type = "DOMAIN"
settings = modifier.domain_settings
settings.resolution_max = 48
settings.use_noise = True

# Force one dependency-graph evaluation of the Fluid Domain modifier. On Blender
# 5.2 this reaches the broken mantaflow binding and crashes the process before
# the print below is reached.
depsgraph = bpy.context.evaluated_depsgraph_get()
depsgraph.update()
domain.evaluated_get(depsgraph)
bpy.context.scene.frame_set(2)

print(
    "SURVIVED: Fluid DOMAIN evaluated without crashing — the upstream Blender "
    "mantaflow bug appears fixed; un-quarantine physics_fluid "
    "(scripts/live_quarantine.txt) and delete this script."
)
sys.exit(0)
