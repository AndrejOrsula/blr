import bpy


def finish(obj, name, location, rotation, scale, color):
    obj.name = name
    obj.location = location
    obj.rotation_euler = rotation
    obj.scale = scale
    obj.color = color


bpy.ops.mesh.primitive_cube_add(
    size=3.4,
    enter_editmode=False,
    align="WORLD",
    location=(0.0, 0.0, 0.35),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "foundation",
    (0.0, 0.0, 0.35),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 0.2),
    (0.22, 0.28, 0.38, 1.0),
)

for floor in range(7):
    height = 0.8 + floor * 0.72
    width = 2.7 - floor * 0.24
    bpy.ops.mesh.primitive_cube_add(
        size=1.0,
        enter_editmode=False,
        align="WORLD",
        location=(0.0, 0.0, height),
        rotation=(0.0, 0.0, 0.0),
    )
    finish(
        bpy.context.object,
        f"tower floor {floor}",
        (0.0, 0.0, height),
        (0.0, 0.0, 0.0),
        (width, width, 0.34),
        (0.32 + floor * 0.045, 0.48 + floor * 0.025, 0.78 - floor * 0.055, 1.0),
    )

bpy.ops.mesh.primitive_cone_add(
    vertices=8,
    radius1=1.05,
    radius2=0.0,
    depth=1.5,
    end_fill_type="NGON",
    calc_uvs=True,
    enter_editmode=False,
    align="WORLD",
    location=(0.0, 0.0, 6.7),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "roof",
    (0.0, 0.0, 6.7),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0),
    (0.92, 0.37, 0.12, 1.0),
)
