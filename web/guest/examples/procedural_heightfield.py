import math

import bpy

for x in range(8):
    for y in range(8):
        fx = x / 7.0
        fy = y / 7.0
        wave = math.sin(fx * 9.0) * math.cos(fy * 8.0)
        height = 0.34 + (wave + 1.0) * 0.44
        color = (
            0.13 + fx * 0.18,
            0.3 + fy * 0.42,
            0.19 + (wave + 1.0) * 0.12,
            1.0,
        )
        location = (x - 3.5, y - 3.5, height * 0.5)
        bpy.ops.mesh.primitive_cube_add(
            size=1.0,
            enter_editmode=False,
            align="WORLD",
            location=location,
            rotation=(0.0, 0.0, 0.0),
        )
        obj = bpy.context.object
        obj.name = f"tile {x}-{y}"
        obj.location = location
        obj.scale = (0.47, 0.47, height * 0.5)
        obj.color = color
