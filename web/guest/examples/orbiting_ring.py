import math

import bpy


def finish(obj, name, location, rotation, scale, color):
    obj.name = name
    obj.location = location
    obj.rotation_euler = rotation
    obj.scale = scale
    obj.color = color


bpy.ops.mesh.primitive_uv_sphere_add(
    segments=24,
    ring_count=12,
    radius=0.92,
    calc_uvs=True,
    enter_editmode=False,
    align="WORLD",
    location=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "central star",
    (0.0, 0.0, 0.0),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0),
    (1.0, 0.48, 0.08, 1.0),
)

bpy.ops.mesh.primitive_torus_add(
    major_segments=48,
    minor_segments=10,
    mode="MAJOR_MINOR",
    major_radius=2.15,
    minor_radius=0.07,
    abso_major_rad=1.0,
    abso_minor_rad=0.25,
    generate_uvs=True,
    align="WORLD",
    location=(0.0, 0.0, 0.0),
    rotation=(0.28, 0.16, 0.0),
)
finish(
    bpy.context.object,
    "tilted orbit",
    (0.0, 0.0, 0.0),
    (0.28, 0.16, 0.0),
    (1.0, 1.0, 1.0),
    (0.16, 0.68, 0.88, 1.0),
)

for moon in range(8):
    angle = math.tau * moon / 8.0
    radius = 0.2 + (moon % 3) * 0.045
    location = (2.15 * math.cos(angle), 2.15 * math.sin(angle), 0.0)
    bpy.ops.mesh.primitive_uv_sphere_add(
        segments=12,
        ring_count=8,
        radius=radius,
        calc_uvs=True,
        enter_editmode=False,
        align="WORLD",
        location=location,
    )
    finish(
        bpy.context.object,
        f"moon {moon}",
        location,
        (0.0, 0.0, 0.0),
        (1.0, 1.0, 1.0),
        (0.38, 0.78 - moon * 0.035, 0.42, 1.0),
    )
