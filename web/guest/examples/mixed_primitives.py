import bpy


def finish(obj, name, location, rotation, scale, color):
    obj.name = name
    obj.location = location
    obj.rotation_euler = rotation
    obj.scale = scale
    obj.color = color


bpy.ops.mesh.primitive_plane_add(
    size=9.0,
    calc_uvs=True,
    enter_editmode=False,
    align="WORLD",
    location=(0.0, 0.0, -0.18),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "ground",
    (0.0, 0.0, -0.18),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0),
    (0.16, 0.22, 0.27, 1.0),
)

bpy.ops.mesh.primitive_cube_add(
    size=1.1,
    enter_editmode=False,
    align="WORLD",
    location=(-2.4, 0.0, 0.45),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "beacon base",
    (-2.4, 0.0, 0.45),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 0.8),
    (0.8, 0.22, 0.16, 1.0),
)

bpy.ops.mesh.primitive_uv_sphere_add(
    segments=20,
    ring_count=12,
    radius=0.72,
    calc_uvs=True,
    enter_editmode=False,
    align="WORLD",
    location=(-2.4, 0.0, 1.55),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "beacon globe",
    (-2.4, 0.0, 1.55),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0),
    (0.98, 0.78, 0.18, 1.0),
)

bpy.ops.mesh.primitive_cylinder_add(
    vertices=20,
    radius=0.58,
    depth=2.0,
    end_fill_type="NGON",
    calc_uvs=True,
    enter_editmode=False,
    align="WORLD",
    location=(0.0, 0.0, 0.82),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "column",
    (0.0, 0.0, 0.82),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0),
    (0.18, 0.56, 0.78, 1.0),
)

bpy.ops.mesh.primitive_cone_add(
    vertices=16,
    radius1=0.86,
    radius2=0.0,
    depth=1.7,
    end_fill_type="NGON",
    calc_uvs=True,
    enter_editmode=False,
    align="WORLD",
    location=(0.0, 0.0, 2.68),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "spire",
    (0.0, 0.0, 2.68),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0),
    (0.9, 0.36, 0.16, 1.0),
)

bpy.ops.mesh.primitive_cone_add(
    vertices=16,
    radius1=0.72,
    radius2=0.3,
    depth=1.5,
    end_fill_type="NGON",
    calc_uvs=True,
    enter_editmode=False,
    align="WORLD",
    location=(2.35, 0.0, 0.8),
    rotation=(0.0, 0.0, 0.0),
)
finish(
    bpy.context.object,
    "frustum",
    (2.35, 0.0, 0.8),
    (0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0),
    (0.68, 0.32, 0.78, 1.0),
)

bpy.ops.mesh.primitive_torus_add(
    major_segments=32,
    minor_segments=12,
    mode="MAJOR_MINOR",
    major_radius=0.82,
    minor_radius=0.14,
    abso_major_rad=1.0,
    abso_minor_rad=0.25,
    generate_uvs=True,
    align="WORLD",
    location=(2.35, 0.0, 1.95),
    rotation=(0.65, 0.2, 0.0),
)
finish(
    bpy.context.object,
    "ring sculpture",
    (2.35, 0.0, 1.95),
    (0.65, 0.2, 0.0),
    (1.0, 1.0, 1.0),
    (0.16, 0.82, 0.58, 1.0),
)
