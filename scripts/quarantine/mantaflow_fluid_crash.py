#!/usr/bin/env python3
"""Minimal upstream reproduction for the `physics_fluid` live-suite quarantine.

Pure `bpy`, no blr code involved: create a Fluid DOMAIN modifier and request
dependency-graph evaluation. On the pinned Blender 5.2.0 runtime (tag v5.2.0),
the bundled Mantaflow callback raises
``AttributeError: 'LevelsetGrid' object has no attribute 'setConst'``. The
callback error is logged, but these calls can return; normal Blender shutdown
then fails (observed exit 139). The marker printed at the end means only that
the script reached the end of its evaluation calls. It is printed before normal
shutdown and is not a success signal.

Run it ONLY under the repository's Docker bpy image (the interpreter and module
layout come from the image; see the top-level Dockerfile):

    "$PYO3_PYTHON" scripts/quarantine/mantaflow_fluid_crash.py

On the pinned Blender 5.2.0 runtime, expect the ``EVALUATION_REACHED`` marker,
Mantaflow callback errors, and a nonzero process exit (observed 139) during
normal shutdown. The marker alone does not indicate that the process survived.
The quarantine rationale for ``crates/blr/tests/physics_fluid.rs`` is the direct
process exit, together with the restored live test reproducing the failure.
Success requires a normal zero exit after shutdown, followed by passing the
restored ``physics_fluid`` test and the full live suite before removing the
quarantine.
"""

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

# Request dependency-graph evaluation. On Blender 5.2 the broken Mantaflow
# callback logs its error here, but evaluation can return and later callbacks
# can fail during normal process shutdown.
depsgraph = bpy.context.evaluated_depsgraph_get()
depsgraph.update()
domain.evaluated_get(depsgraph)
bpy.context.scene.frame_set(2)

print(
    "EVALUATION_REACHED: Fluid DOMAIN dependency-graph calls returned; "
    "normal Blender shutdown is still pending.",
    flush=True,
)
