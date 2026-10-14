//! Mesh primitive constructors (ergonomics over `bpy.ops.mesh.primitive_*_add`).
#![allow(clippy::too_many_arguments)]
use crate::runtime::SessionAccess;
use crate::types::objects::creation::operator_created_object;
use crate::{
    bpy,
    enums::Alignment,
    error::BlError,
    result::Result,
    types::objects::{mesh::MeshExt, object::ObjectExt},
    utils::pyx::finish_with_cleanup,
};
use blr_sys::bpy::types::{IDMethods, Mesh, Object, Object_mode};
use pyo3::{intern, prelude::*, types::PyDict};

/// Builds a keyword dict from string-literal keys.
macro_rules! kw {
    ($py:ident { $($key:literal : $value:expr_2021),* $(,)? }) => {{
        let dict = PyDict::new($py);
        $( dict.set_item(intern!($py, $key), $value)?; )*
        dict
    }};
}

// Hard limits from Blender 5.2's primitive operator declarations. The pinned RNA schema records
// the argument shapes and enum values, but not these C/Python property bounds.
const MESH_ADD_VERTS_MAX: u32 = 10_000_000;
const UV_SPHERE_SEGMENTS_MAX: u32 = MESH_ADD_VERTS_MAX / 100;
const ICOSPHERE_SUBDIVISIONS_MAX: u32 = 10;
const TORUS_SEGMENTS_MAX: u32 = 256;
const TORUS_RADIUS_MAX: f64 = 10_000.0;
// Blender's `OBJECT_ADD_SIZE_MAXF` is a float literal. Preserve its rounded f32 value when
// widening it to the f64 API type, rather than using the nearby decimal f64 value.
const OBJECT_ADD_SIZE_MAX: f64 = 1.0e12_f32 as f64;
// AddTorus inherits Python's FloatVectorProperty defaults, whose hard range is [-FLT_MAX, FLT_MAX]
// after Blender parses the Python property definition as C floats.
const TORUS_TRANSFORM_MAX: f64 = f32::MAX as f64;
const EDIT_PRIMITIVE_OPERATION: &str = "add mesh primitive in Edit mode";

fn invalid_parameter(operation: &str, parameter: &str, reason: impl std::fmt::Display) -> BlError {
    BlError::ValueError(format!("{operation} parameter '{parameter}' {reason}"))
}

fn validate_count(operation: &str, parameter: &str, value: u32, min: u32, max: u32) -> Result<()> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(invalid_parameter(
            operation,
            parameter,
            format_args!("must be in the range {min}..={max} (got {value})"),
        ))
    }
}

fn validate_distance(operation: &str, parameter: &str, value: f64) -> Result<()> {
    validate_distance_with_max(operation, parameter, value, OBJECT_ADD_SIZE_MAX)
}

fn validate_distance_with_max(
    operation: &str,
    parameter: &str,
    value: f64,
    max: f64,
) -> Result<()> {
    if value.is_finite() && (0.0..=max).contains(&value) {
        Ok(())
    } else {
        Err(invalid_parameter(
            operation,
            parameter,
            format_args!("must be finite and in the range 0..={max} (got {value})"),
        ))
    }
}

pub(crate) fn validate_transform(
    operation: &str,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    validate_transform_with_max(
        operation,
        location,
        rotation,
        Some(scale),
        OBJECT_ADD_SIZE_MAX,
    )
}

fn validate_transform_with_max(
    operation: &str,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: Option<[f64; 3]>,
    max: f64,
) -> Result<()> {
    for (parameter, values) in [("location", location), ("rotation", rotation)] {
        for value in values {
            if !value.is_finite() || value.abs() > max {
                return Err(invalid_parameter(
                    operation,
                    parameter,
                    format_args!(
                        "must contain only finite values in the range -{max}..={max} (got {value})"
                    ),
                ));
            }
        }
    }
    if let Some(values) = scale {
        for value in values {
            if !value.is_finite() || value.abs() > max {
                return Err(invalid_parameter(
                    operation,
                    "scale",
                    format_args!(
                        "must contain only finite values in the range -{max}..={max} (got {value})"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn validate_enum(operation: &str, parameter: &str, value: &str, valid: &[&str]) -> Result<()> {
    if valid.contains(&value) {
        Ok(())
    } else {
        Err(invalid_parameter(
            operation,
            parameter,
            format_args!("must be one of {valid:?} (got '{value}')"),
        ))
    }
}

fn validate_circle(
    vertices: u32,
    radius: f64,
    fill_type: &str,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_circle_add";
    validate_count(operation, "vertices", vertices, 3, MESH_ADD_VERTS_MAX)?;
    validate_distance(operation, "radius", radius)?;
    validate_enum(
        operation,
        "fill_type",
        fill_type,
        &["NOTHING", "NGON", "TRIFAN"],
    )?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_cone(
    vertices: u32,
    radius1: f64,
    radius2: f64,
    depth: f64,
    end_fill_type: &str,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_cone_add";
    validate_count(operation, "vertices", vertices, 3, MESH_ADD_VERTS_MAX)?;
    validate_distance(operation, "radius1", radius1)?;
    validate_distance(operation, "radius2", radius2)?;
    validate_distance(operation, "depth", depth)?;
    validate_enum(
        operation,
        "end_fill_type",
        end_fill_type,
        &["NOTHING", "NGON", "TRIFAN"],
    )?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_cylinder(
    vertices: u32,
    radius: f64,
    depth: f64,
    end_fill_type: &str,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_cylinder_add";
    validate_count(operation, "vertices", vertices, 3, MESH_ADD_VERTS_MAX)?;
    validate_distance(operation, "radius", radius)?;
    validate_distance(operation, "depth", depth)?;
    validate_enum(
        operation,
        "end_fill_type",
        end_fill_type,
        &["NOTHING", "NGON", "TRIFAN"],
    )?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_grid(
    x_subdivisions: u32,
    y_subdivisions: u32,
    size: f64,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_grid_add";
    validate_count(
        operation,
        "x_subdivisions",
        x_subdivisions,
        1,
        MESH_ADD_VERTS_MAX,
    )?;
    validate_count(
        operation,
        "y_subdivisions",
        y_subdivisions,
        1,
        MESH_ADD_VERTS_MAX,
    )?;
    validate_distance(operation, "size", size)?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_ico_sphere(
    subdivisions: u32,
    radius: f64,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_ico_sphere_add";
    validate_count(
        operation,
        "subdivisions",
        subdivisions,
        1,
        ICOSPHERE_SUBDIVISIONS_MAX,
    )?;
    validate_distance(operation, "radius", radius)?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_uv_sphere(
    segments: u32,
    ring_count: u32,
    radius: f64,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_uv_sphere_add";
    validate_count(operation, "segments", segments, 3, UV_SPHERE_SEGMENTS_MAX)?;
    validate_count(
        operation,
        "ring_count",
        ring_count,
        3,
        UV_SPHERE_SEGMENTS_MAX,
    )?;
    validate_distance(operation, "radius", radius)?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_size(
    operation: &str,
    size: f64,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    validate_distance(operation, "size", size)?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_torus(
    major_segments: u32,
    minor_segments: u32,
    mode: &str,
    major_radius: f64,
    minor_radius: f64,
    abso_major_rad: f64,
    abso_minor_rad: f64,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<()> {
    let operation = "primitive_torus_add";
    validate_count(
        operation,
        "major_segments",
        major_segments,
        3,
        TORUS_SEGMENTS_MAX,
    )?;
    validate_count(
        operation,
        "minor_segments",
        minor_segments,
        3,
        TORUS_SEGMENTS_MAX,
    )?;
    validate_enum(operation, "mode", mode, &["MAJOR_MINOR", "EXT_INT"])?;
    validate_distance_with_max(operation, "major_radius", major_radius, TORUS_RADIUS_MAX)?;
    validate_distance_with_max(operation, "minor_radius", minor_radius, TORUS_RADIUS_MAX)?;
    validate_distance_with_max(
        operation,
        "abso_major_rad",
        abso_major_rad,
        TORUS_RADIUS_MAX,
    )?;
    validate_distance_with_max(
        operation,
        "abso_minor_rad",
        abso_minor_rad,
        TORUS_RADIUS_MAX,
    )?;
    if mode == "EXT_INT" && abso_major_rad < abso_minor_rad {
        return Err(invalid_parameter(
            operation,
            "abso_major_rad",
            format_args!(
                "must be greater than or equal to abso_minor_rad in EXT_INT mode (got {abso_major_rad} < {abso_minor_rad})"
            ),
        ));
    }
    // Torus has no scale argument in its Blender 5.2 operator. Its AddObjectHelper transform
    // vectors retain FloatVectorProperty's wider float hard bounds.
    validate_transform_with_max(operation, location, rotation, None, TORUS_TRANSFORM_MAX)
}

fn partial_primitive_failure(error: BlError, completed_steps: usize) -> BlError {
    BlError::PartialMutation {
        operation: EDIT_PRIMITIVE_OPERATION,
        completed_steps,
        source: Box::new(error),
    }
}

fn contains_partial_mutation(error: &BlError) -> bool {
    match error {
        BlError::PartialMutation { .. } => true,
        BlError::PrimaryAndCleanup { primary, cleanup } => {
            contains_partial_mutation(primary) || contains_partial_mutation(cleanup)
        }
        _ => false,
    }
}

/// Handles an Edit-mode entry failure. `ObjectExt::set_mode` reports a structural partial result
/// when Blender may have entered Edit mode despite returning an error; in that case the deferred
/// context snapshot must be consumed by a best-effort Object-mode transition. Proven preflight
/// errors are returned directly, so they do not trigger an unnecessary mode operation. The
/// uncertain entry is retained as the source of a primitive-level partial result with zero
/// completed primitive steps.
fn finish_primitive_edit_entry<T>(
    entry: Result<T>,
    cleanup: impl FnOnce() -> Result<()>,
) -> Result<T> {
    match entry {
        Err(error) if contains_partial_mutation(&error) => {
            finish_with_cleanup(Err(partial_primitive_failure(error, 0)), cleanup())
        }
        result => result,
    }
}

fn finish_primitive_edit_mode<T>(operator: Result<T>, exit: Result<()>) -> Result<T> {
    let operator = operator.map_err(|error| partial_primitive_failure(error, 1));
    match (operator, exit) {
        (Ok(_), Err(error)) => Err(partial_primitive_failure(error, 1)),
        (operator, exit) => finish_with_cleanup(operator, exit),
    }
}

/// Constructs new objects from mesh primitives (each leaves the new object active).
///
/// Numeric and enum arguments are checked against Blender 5.2's operator bounds before changing
/// mode or creating a data-block.
pub trait ObjectPrimitivesExt: Sized {
    /// Creates a new circle mesh object (`mesh.primitive_circle_add`).
    fn new_mesh_primitive_circle(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new cone mesh object (`mesh.primitive_cone_add`).
    fn new_mesh_primitive_cone(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius1: f64,
        radius2: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new cube mesh object (`mesh.primitive_cube_add`).
    fn new_mesh_primitive_cube(
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new cylinder mesh object (`mesh.primitive_cylinder_add`).
    fn new_mesh_primitive_cylinder(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new grid mesh object (`mesh.primitive_grid_add`).
    fn new_mesh_primitive_grid(
        access: SessionAccess<'_, '_>,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new icosphere mesh object (`mesh.primitive_ico_sphere_add`).
    fn new_mesh_primitive_ico_sphere(
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new Suzanne (monkey) mesh object (`mesh.primitive_monkey_add`).
    fn new_mesh_primitive_monkey(
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new plane mesh object (`mesh.primitive_plane_add`).
    fn new_mesh_primitive_plane(
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new torus mesh object (`mesh.primitive_torus_add`).
    fn new_mesh_primitive_torus(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
        major_segments: u32,
        minor_segments: u32,
        mode: &str,
        major_radius: f64,
        minor_radius: f64,
        abso_major_rad: f64,
        abso_minor_rad: f64,
        generate_uvs: bool,
    ) -> Result<Object>;
    /// Creates a new UV sphere mesh object (`mesh.primitive_uv_sphere_add`).
    fn new_mesh_primitive_uv_sphere(
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
}

impl ObjectPrimitivesExt for Object {
    fn new_mesh_primitive_circle(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_circle(vertices, radius, fill_type, location, rotation, scale)?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "fill_type": fill_type,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_circle_add", &kwargs)
    }

    fn new_mesh_primitive_cone(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius1: f64,
        radius2: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_cone(
            vertices,
            radius1,
            radius2,
            depth,
            end_fill_type,
            location,
            rotation,
            scale,
        )?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius1": radius1, "radius2": radius2, "depth": depth,
            "end_fill_type": end_fill_type, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_cone_add", &kwargs)
    }

    fn new_mesh_primitive_cube(
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_size("primitive_cube_add", size, location, rotation, scale)?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_cube_add", &kwargs)
    }

    fn new_mesh_primitive_cylinder(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_cylinder(
            vertices,
            radius,
            depth,
            end_fill_type,
            location,
            rotation,
            scale,
        )?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "depth": depth, "end_fill_type": end_fill_type,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_cylinder_add", &kwargs)
    }

    fn new_mesh_primitive_grid(
        access: SessionAccess<'_, '_>,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_grid(
            x_subdivisions,
            y_subdivisions,
            size,
            location,
            rotation,
            scale,
        )?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "x_subdivisions": x_subdivisions, "y_subdivisions": y_subdivisions, "size": size,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_grid_add", &kwargs)
    }

    fn new_mesh_primitive_ico_sphere(
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_ico_sphere(subdivisions, radius, location, rotation, scale)?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "subdivisions": subdivisions, "radius": radius, "calc_uvs": calc_uvs,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_ico_sphere_add", &kwargs)
    }

    fn new_mesh_primitive_monkey(
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_size("primitive_monkey_add", size, location, rotation, scale)?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_monkey_add", &kwargs)
    }

    fn new_mesh_primitive_plane(
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_size("primitive_plane_add", size, location, rotation, scale)?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_plane_add", &kwargs)
    }

    fn new_mesh_primitive_torus(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
        major_segments: u32,
        minor_segments: u32,
        mode: &str,
        major_radius: f64,
        minor_radius: f64,
        abso_major_rad: f64,
        abso_minor_rad: f64,
        generate_uvs: bool,
    ) -> Result<Object> {
        validate_torus(
            major_segments,
            minor_segments,
            mode,
            major_radius,
            minor_radius,
            abso_major_rad,
            abso_minor_rad,
            location,
            rotation,
        )?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "align": Alignment::World, "location": location, "rotation": rotation,
            "major_segments": major_segments, "minor_segments": minor_segments, "mode": mode,
            "major_radius": major_radius, "minor_radius": minor_radius,
            "abso_major_rad": abso_major_rad, "abso_minor_rad": abso_minor_rad,
            "generate_uvs": generate_uvs,
        });
        operator_created_object(access, "mesh", "primitive_torus_add", &kwargs)
    }

    fn new_mesh_primitive_uv_sphere(
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_uv_sphere(segments, ring_count, radius, location, rotation, scale)?;
        let py = access.raw_python();
        Self::force_object_mode(access)?;
        let kwargs = kw!(py {
            "segments": segments, "ring_count": ring_count, "radius": radius, "calc_uvs": calc_uvs,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        operator_created_object(access, "mesh", "primitive_uv_sphere_add", &kwargs)
    }
}

/// Runs a `mesh.primitive_*_add` op against an existing mesh: resolve the parent object, enter
/// its edit mode, run the op, then unconditionally return to Object mode (committing the bmesh
/// edits). Shared body for every [`MeshPrimitivesExt`] method.
fn add_primitive_in_edit_mode<'py>(
    mesh: &Mesh,
    access: SessionAccess<'_, 'py>,
    op: &str,
    kwargs: &Bound<'py, PyDict>,
) -> Result<()> {
    let py = access.raw_python();
    // Resolve the parent object before entering edit mode so we can exit it unconditionally.
    let parent = match mesh.find_parent_object(access)? {
        Some(parent) => parent,
        None => {
            let name = mesh.name(py)?;
            return Err(BlError::ValueError(format!(
                "Mesh '{name}' has no parent object"
            )));
        }
    };
    let entry = mesh.set_edit_mode(access);
    if let Err(error) = entry {
        return finish_primitive_edit_entry(Err(error), || {
            ObjectExt::set_mode(&parent, access, Object_mode::Object)
        });
    }
    let result: Result<()> = bpy::ops_call(py, "mesh", op, kwargs).map(|_| ());
    // Always return to Object mode (commits bmesh edits). Once Edit mode has been entered, both
    // an operator error is uncertain with respect to geometry, so classify it as a partial
    // mutation before combining the primary and cleanup diagnostics.
    let exited = ObjectExt::set_mode(&parent, access, Object_mode::Object);
    finish_primitive_edit_mode(result, exited)
}

/// Adds mesh primitives to an existing mesh (entering the parent object's edit mode first).
///
/// Mirrors [`ObjectPrimitivesExt`]'s constructors one-for-one, but appends the primitive to the
/// receiver's geometry instead of creating a new object.
///
/// Numeric and enum arguments are checked against Blender 5.2's operator bounds before the
/// receiver changes mode. After Edit mode is entered, an operator failure is reported as
/// [`crate::BlError::PartialMutation`] because Blender may have changed the edit mesh before
/// returning the error. A mode-exit failure is also reported as [`crate::BlError::PartialMutation`]
/// because the operator has already run; when both the operator and cleanup fail, both diagnostics
/// are retained. If mode entry itself reports an uncertain structural failure, the helper attempts
/// an Object-mode transition so Blender can commit/close the edit mesh and restore the deferred
/// selection/active-object snapshot; a cleanup failure is retained alongside the entry error.
pub trait MeshPrimitivesExt: Sized {
    /// Adds a circle primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_circle(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a cone primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_cone(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius1: f64,
        radius2: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a cube primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_cube(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a cylinder primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_cylinder(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a grid primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_grid(
        &self,
        access: SessionAccess<'_, '_>,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds an icosphere primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_ico_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a Suzanne (monkey) primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_monkey(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a plane primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_plane(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a torus primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_torus(
        &self,
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
        major_segments: u32,
        minor_segments: u32,
        mode: &str,
        major_radius: f64,
        minor_radius: f64,
        abso_major_rad: f64,
        abso_minor_rad: f64,
        generate_uvs: bool,
    ) -> Result<()>;
    /// Adds a UV sphere primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_uv_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
}

impl MeshPrimitivesExt for Mesh {
    fn add_primitive_circle(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_circle(vertices, radius, fill_type, location, rotation, scale)?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "fill_type": fill_type,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_circle_add", &kwargs)
    }

    fn add_primitive_cone(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius1: f64,
        radius2: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_cone(
            vertices,
            radius1,
            radius2,
            depth,
            end_fill_type,
            location,
            rotation,
            scale,
        )?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "vertices": vertices, "radius1": radius1, "radius2": radius2, "depth": depth,
            "end_fill_type": end_fill_type, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_cone_add", &kwargs)
    }

    fn add_primitive_cube(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_size("primitive_cube_add", size, location, rotation, scale)?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_cube_add", &kwargs)
    }

    fn add_primitive_cylinder(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_cylinder(
            vertices,
            radius,
            depth,
            end_fill_type,
            location,
            rotation,
            scale,
        )?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "depth": depth, "end_fill_type": end_fill_type,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_cylinder_add", &kwargs)
    }

    fn add_primitive_grid(
        &self,
        access: SessionAccess<'_, '_>,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_grid(
            x_subdivisions,
            y_subdivisions,
            size,
            location,
            rotation,
            scale,
        )?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "x_subdivisions": x_subdivisions, "y_subdivisions": y_subdivisions, "size": size,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_grid_add", &kwargs)
    }

    fn add_primitive_ico_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_ico_sphere(subdivisions, radius, location, rotation, scale)?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "subdivisions": subdivisions, "radius": radius, "calc_uvs": calc_uvs,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_ico_sphere_add", &kwargs)
    }

    fn add_primitive_monkey(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_size("primitive_monkey_add", size, location, rotation, scale)?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_monkey_add", &kwargs)
    }

    fn add_primitive_plane(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_size("primitive_plane_add", size, location, rotation, scale)?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_plane_add", &kwargs)
    }

    fn add_primitive_torus(
        &self,
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
        major_segments: u32,
        minor_segments: u32,
        mode: &str,
        major_radius: f64,
        minor_radius: f64,
        abso_major_rad: f64,
        abso_minor_rad: f64,
        generate_uvs: bool,
    ) -> Result<()> {
        validate_torus(
            major_segments,
            minor_segments,
            mode,
            major_radius,
            minor_radius,
            abso_major_rad,
            abso_minor_rad,
            location,
            rotation,
        )?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "align": Alignment::World, "location": location, "rotation": rotation,
            "major_segments": major_segments, "minor_segments": minor_segments, "mode": mode,
            "major_radius": major_radius, "minor_radius": minor_radius,
            "abso_major_rad": abso_major_rad, "abso_minor_rad": abso_minor_rad,
            "generate_uvs": generate_uvs,
        });
        add_primitive_in_edit_mode(self, access, "primitive_torus_add", &kwargs)
    }

    fn add_primitive_uv_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_uv_sphere(segments, ring_count, radius, location, rotation, scale)?;
        let py = access.raw_python();
        let kwargs = kw!(py {
            "segments": segments, "ring_count": ring_count, "radius": radius, "calc_uvs": calc_uvs,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_uv_sphere_add", &kwargs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitive_validation_matches_blender_hard_bounds() {
        let object_transform_next = f64::from_bits(OBJECT_ADD_SIZE_MAX.to_bits() + 1);
        let torus_transform_next = f64::from_bits(TORUS_TRANSFORM_MAX.to_bits() + 1);
        let torus_radius_next = f64::from_bits(TORUS_RADIUS_MAX.to_bits() + 1);

        assert_eq!(OBJECT_ADD_SIZE_MAX, 999_999_995_904.0);
        assert!(
            validate_size(
                "primitive_cube_add",
                OBJECT_ADD_SIZE_MAX,
                [OBJECT_ADD_SIZE_MAX; 3],
                [OBJECT_ADD_SIZE_MAX; 3],
                [OBJECT_ADD_SIZE_MAX; 3]
            )
            .is_ok()
        );
        assert!(matches!(
            validate_size(
                "primitive_cube_add",
                1.0e12,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("size")
        ));
        assert!(matches!(
            validate_size(
                "primitive_cube_add",
                object_transform_next,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("size")
        ));
        assert!(matches!(
            validate_size(
                "primitive_cube_add",
                1.0,
                [object_transform_next; 3],
                [0.0; 3],
                [1.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("location")
        ));
        assert!(matches!(
            validate_size(
                "primitive_cube_add",
                1.0,
                [0.0; 3],
                [object_transform_next; 3],
                [1.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("rotation")
        ));
        assert!(matches!(
            validate_size(
                "primitive_cube_add",
                1.0,
                [0.0; 3],
                [0.0; 3],
                [object_transform_next; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("scale")
        ));

        assert!(
            validate_torus(
                256,
                256,
                "MAJOR_MINOR",
                10_000.0,
                10_000.0,
                10_000.0,
                10_000.0,
                [TORUS_TRANSFORM_MAX; 3],
                [-TORUS_TRANSFORM_MAX; 3]
            )
            .is_ok()
        );
        assert!(matches!(
            validate_torus(
                256,
                256,
                "MAJOR_MINOR",
                10_000.0,
                10_000.0,
                10_000.0,
                10_000.0,
                [torus_transform_next; 3],
                [0.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("location")
        ));
        assert!(matches!(
            validate_torus(
                256,
                256,
                "MAJOR_MINOR",
                10_000.0,
                10_000.0,
                10_000.0,
                10_000.0,
                [0.0; 3],
                [torus_transform_next; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("rotation")
        ));
        assert!(matches!(
            validate_torus(
                256,
                256,
                "MAJOR_MINOR",
                torus_radius_next,
                0.25,
                1.25,
                0.75,
                [0.0; 3],
                [0.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("major_radius")
        ));

        assert!(validate_circle(3, 0.0, "NOTHING", [0.0; 3], [0.0; 3], [0.0; 3]).is_ok());
        assert!(
            validate_circle(
                MESH_ADD_VERTS_MAX,
                1.0,
                "NOTHING",
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            )
            .is_ok()
        );
        assert!(
            validate_circle(
                MESH_ADD_VERTS_MAX - 1,
                1.0,
                "NOTHING",
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            )
            .is_ok()
        );
        assert!(
            validate_uv_sphere(
                UV_SPHERE_SEGMENTS_MAX,
                UV_SPHERE_SEGMENTS_MAX,
                1.0,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            )
            .is_ok()
        );
        assert!(matches!(
            validate_uv_sphere(
                UV_SPHERE_SEGMENTS_MAX + 1,
                UV_SPHERE_SEGMENTS_MAX,
                1.0,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("segments")
        ));
        assert!(matches!(
            validate_circle(2, 1.0, "NOTHING", [0.0; 3], [0.0; 3], [1.0; 3]),
            Err(BlError::ValueError(message)) if message.contains("vertices")
        ));
        assert!(matches!(
            validate_circle(3, f64::NAN, "NOTHING", [0.0; 3], [0.0; 3], [1.0; 3]),
            Err(BlError::ValueError(message)) if message.contains("radius")
        ));
        assert!(matches!(
            validate_circle(3, 1.0, "UNKNOWN", [0.0; 3], [0.0; 3], [1.0; 3]),
            Err(BlError::ValueError(message)) if message.contains("fill_type")
        ));
        assert!(matches!(
            validate_torus(
                2,
                3,
                "MAJOR_MINOR",
                1.0,
                0.25,
                1.25,
                0.75,
                [0.0; 3],
                [0.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("major_segments")
        ));
        assert!(matches!(
            validate_torus(
                257,
                3,
                "MAJOR_MINOR",
                1.0,
                0.25,
                1.25,
                0.75,
                [0.0; 3],
                [0.0; 3]
            ),
            Err(BlError::ValueError(message)) if message.contains("major_segments")
        ));
    }

    #[test]
    fn primitive_validation_table_covers_numeric_fields_and_transforms() {
        type CountValidator = fn(u32) -> Result<()>;
        type DistanceValidator = fn(f64) -> Result<()>;
        type TransformValidator = fn([f64; 3], [f64; 3], [f64; 3]) -> Result<()>;

        let count_cases: &[(&str, &str, u32, u32, CountValidator)] = &[
            (
                "circle vertices",
                "vertices",
                3,
                MESH_ADD_VERTS_MAX,
                |value| validate_circle(value, 1.0, "NOTHING", [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "cone vertices",
                "vertices",
                3,
                MESH_ADD_VERTS_MAX,
                |value| validate_cone(value, 1.0, 0.5, 2.0, "NGON", [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "cylinder vertices",
                "vertices",
                3,
                MESH_ADD_VERTS_MAX,
                |value| validate_cylinder(value, 1.0, 2.0, "NGON", [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "grid x subdivisions",
                "x_subdivisions",
                1,
                MESH_ADD_VERTS_MAX,
                |value| validate_grid(value, 4, 2.0, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "grid y subdivisions",
                "y_subdivisions",
                1,
                MESH_ADD_VERTS_MAX,
                |value| validate_grid(4, value, 2.0, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "icosphere subdivisions",
                "subdivisions",
                1,
                ICOSPHERE_SUBDIVISIONS_MAX,
                |value| validate_ico_sphere(value, 1.0, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "uv sphere segments",
                "segments",
                3,
                UV_SPHERE_SEGMENTS_MAX,
                |value| validate_uv_sphere(value, 8, 1.0, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "uv sphere ring count",
                "ring_count",
                3,
                UV_SPHERE_SEGMENTS_MAX,
                |value| validate_uv_sphere(8, value, 1.0, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "torus major segments",
                "major_segments",
                3,
                TORUS_SEGMENTS_MAX,
                |value| {
                    validate_torus(
                        value,
                        6,
                        "MAJOR_MINOR",
                        1.0,
                        0.25,
                        1.25,
                        0.75,
                        [0.0; 3],
                        [0.0; 3],
                    )
                },
            ),
            (
                "torus minor segments",
                "minor_segments",
                3,
                TORUS_SEGMENTS_MAX,
                |value| {
                    validate_torus(
                        8,
                        value,
                        "MAJOR_MINOR",
                        1.0,
                        0.25,
                        1.25,
                        0.75,
                        [0.0; 3],
                        [0.0; 3],
                    )
                },
            ),
        ];
        for &(label, parameter, min, max, validate) in count_cases {
            assert!(validate(min).is_ok(), "{label} minimum must be accepted");
            assert!(validate(max).is_ok(), "{label} maximum must be accepted");
            assert!(
                matches!(
                    validate(min - 1),
                    Err(BlError::ValueError(message)) if message.contains(parameter)
                ),
                "{label} below minimum must be rejected"
            );
            assert!(
                matches!(
                    validate(max + 1),
                    Err(BlError::ValueError(message)) if message.contains(parameter)
                ),
                "{label} above maximum must be rejected"
            );
        }

        let distance_cases: &[(&str, &str, f64, DistanceValidator)] = &[
            ("circle radius", "radius", OBJECT_ADD_SIZE_MAX, |value| {
                validate_circle(8, value, "NOTHING", [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("cone radius1", "radius1", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cone(8, value, 0.5, 2.0, "NGON", [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("cone radius2", "radius2", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cone(8, 1.0, value, 2.0, "NGON", [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("cone depth", "depth", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cone(8, 1.0, 0.5, value, "NGON", [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("cube size", "size", OBJECT_ADD_SIZE_MAX, |value| {
                validate_size("primitive_cube_add", value, [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("cylinder radius", "radius", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cylinder(8, value, 2.0, "NGON", [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("cylinder depth", "depth", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cylinder(8, 1.0, value, "NGON", [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("grid size", "size", OBJECT_ADD_SIZE_MAX, |value| {
                validate_grid(4, 4, value, [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("icosphere radius", "radius", OBJECT_ADD_SIZE_MAX, |value| {
                validate_ico_sphere(2, value, [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("monkey size", "size", OBJECT_ADD_SIZE_MAX, |value| {
                validate_size("primitive_monkey_add", value, [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("plane size", "size", OBJECT_ADD_SIZE_MAX, |value| {
                validate_size("primitive_plane_add", value, [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("uv sphere radius", "radius", OBJECT_ADD_SIZE_MAX, |value| {
                validate_uv_sphere(8, 6, value, [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            (
                "torus major radius",
                "major_radius",
                TORUS_RADIUS_MAX,
                |value| {
                    validate_torus(
                        8,
                        6,
                        "MAJOR_MINOR",
                        value,
                        0.25,
                        1.25,
                        0.75,
                        [0.0; 3],
                        [0.0; 3],
                    )
                },
            ),
            (
                "torus minor radius",
                "minor_radius",
                TORUS_RADIUS_MAX,
                |value| {
                    validate_torus(
                        8,
                        6,
                        "MAJOR_MINOR",
                        1.0,
                        value,
                        1.25,
                        0.75,
                        [0.0; 3],
                        [0.0; 3],
                    )
                },
            ),
            (
                "torus absolute major radius",
                "abso_major_rad",
                TORUS_RADIUS_MAX,
                |value| {
                    validate_torus(
                        8,
                        6,
                        "MAJOR_MINOR",
                        1.0,
                        0.25,
                        value,
                        0.75,
                        [0.0; 3],
                        [0.0; 3],
                    )
                },
            ),
            (
                "torus absolute minor radius",
                "abso_minor_rad",
                TORUS_RADIUS_MAX,
                |value| {
                    validate_torus(
                        8,
                        6,
                        "MAJOR_MINOR",
                        1.0,
                        0.25,
                        1.25,
                        value,
                        [0.0; 3],
                        [0.0; 3],
                    )
                },
            ),
        ];
        for &(label, parameter, max, validate) in distance_cases {
            let above_max = f64::from_bits(max.to_bits() + 1);
            for (case, value, accepted) in [
                ("zero", 0.0, true),
                ("maximum", max, true),
                ("negative", -f64::EPSILON, false),
                ("above maximum", above_max, false),
                ("NaN", f64::NAN, false),
                ("positive infinity", f64::INFINITY, false),
                ("negative infinity", f64::NEG_INFINITY, false),
            ] {
                let result = validate(value);
                if accepted {
                    assert!(result.is_ok(), "{label} {case} must be accepted");
                } else {
                    assert!(
                        matches!(result, Err(BlError::ValueError(message)) if message.contains(parameter)),
                        "{label} {case} must be rejected"
                    );
                }
            }
        }

        let transform_cases: &[(&str, f64, bool, TransformValidator)] = &[
            (
                "circle transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_circle(8, 1.0, "NOTHING", location, rotation, scale)
                },
            ),
            (
                "cone transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_cone(8, 1.0, 0.5, 2.0, "NGON", location, rotation, scale)
                },
            ),
            (
                "cube transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_size("primitive_cube_add", 1.0, location, rotation, scale)
                },
            ),
            (
                "cylinder transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_cylinder(8, 1.0, 2.0, "NGON", location, rotation, scale)
                },
            ),
            (
                "grid transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| validate_grid(4, 4, 2.0, location, rotation, scale),
            ),
            (
                "icosphere transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| validate_ico_sphere(2, 1.0, location, rotation, scale),
            ),
            (
                "monkey transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_size("primitive_monkey_add", 1.0, location, rotation, scale)
                },
            ),
            (
                "plane transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_size("primitive_plane_add", 1.0, location, rotation, scale)
                },
            ),
            (
                "torus transforms",
                TORUS_TRANSFORM_MAX,
                false,
                |location, rotation, _scale| {
                    validate_torus(
                        8,
                        6,
                        "MAJOR_MINOR",
                        1.0,
                        0.25,
                        1.25,
                        0.75,
                        location,
                        rotation,
                    )
                },
            ),
            (
                "uv sphere transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_uv_sphere(8, 6, 1.0, location, rotation, scale)
                },
            ),
        ];
        for &(label, max, has_scale, validate) in transform_cases {
            let above_max = f64::from_bits(max.to_bits() + 1);
            let mut boundaries = vec![
                ("location", [max; 3], [0.0; 3], [1.0; 3]),
                ("rotation", [0.0; 3], [max; 3], [1.0; 3]),
            ];
            if has_scale {
                boundaries.push(("scale", [0.0; 3], [0.0; 3], [max; 3]));
            }
            for (parameter, location, rotation, scale) in boundaries {
                assert!(
                    validate(location, rotation, scale).is_ok(),
                    "{label} {parameter} maximum must be accepted"
                );
                let mut negative_location = location;
                let mut negative_rotation = rotation;
                let mut negative_scale = scale;
                match parameter {
                    "location" => negative_location = [-max; 3],
                    "rotation" => negative_rotation = [-max; 3],
                    "scale" => negative_scale = [-max; 3],
                    _ => unreachable!("table parameter is exhaustive"),
                }
                assert!(
                    validate(negative_location, negative_rotation, negative_scale).is_ok(),
                    "{label} {parameter} negative maximum must be accepted"
                );
                for (case, value) in [
                    ("above maximum", above_max),
                    ("NaN", f64::NAN),
                    ("positive infinity", f64::INFINITY),
                    ("negative infinity", f64::NEG_INFINITY),
                ] {
                    let mut invalid_location = [0.0; 3];
                    let mut invalid_rotation = [0.0; 3];
                    let mut invalid_scale = [1.0; 3];
                    match parameter {
                        "location" => invalid_location[0] = value,
                        "rotation" => invalid_rotation[0] = value,
                        "scale" => invalid_scale[0] = value,
                        _ => unreachable!("table parameter is exhaustive"),
                    }
                    let result = validate(invalid_location, invalid_rotation, invalid_scale);
                    assert!(
                        matches!(result, Err(BlError::ValueError(message)) if message.contains(parameter)),
                        "{label} {parameter} {case} must be rejected"
                    );
                }
            }
        }
    }

    #[test]
    fn primitive_validation_table_covers_enum_fields() {
        type EnumValidator = fn(&str) -> Result<()>;
        let enum_cases: &[(&str, &str, &[&str], EnumValidator)] = &[
            (
                "circle fill_type",
                "fill_type",
                &["NOTHING", "NGON", "TRIFAN"],
                |value| validate_circle(8, 1.0, value, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "cone end_fill_type",
                "end_fill_type",
                &["NOTHING", "NGON", "TRIFAN"],
                |value| validate_cone(8, 1.0, 0.5, 2.0, value, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "cylinder end_fill_type",
                "end_fill_type",
                &["NOTHING", "NGON", "TRIFAN"],
                |value| validate_cylinder(8, 1.0, 2.0, value, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            ("torus mode", "mode", &["MAJOR_MINOR", "EXT_INT"], |value| {
                validate_torus(8, 6, value, 1.0, 0.25, 1.25, 0.75, [0.0; 3], [0.0; 3])
            }),
        ];
        for &(label, parameter, valid_values, validate) in enum_cases {
            for &value in valid_values {
                assert!(
                    validate(value).is_ok(),
                    "{label} token {value} must be accepted"
                );
            }
            assert!(
                matches!(
                    validate("INVALID"),
                    Err(BlError::ValueError(message)) if message.contains(parameter)
                ),
                "{label} unknown token must be rejected"
            );
        }
    }

    #[test]
    fn torus_ext_int_requires_outer_radius_not_below_inner_radius() {
        let valid = |mode: &str, abso_major_rad: f64, abso_minor_rad: f64| {
            validate_torus(
                8,
                6,
                mode,
                1.0,
                0.25,
                abso_major_rad,
                abso_minor_rad,
                [0.0; 3],
                [0.0; 3],
            )
        };

        assert!(valid("EXT_INT", 1.25, 1.25).is_ok());
        assert!(valid("MAJOR_MINOR", 0.75, 1.25).is_ok());
        assert!(matches!(
            valid("EXT_INT", 0.75, 1.25),
            Err(BlError::ValueError(message))
                if message.contains("abso_major_rad") && message.contains("EXT_INT")
        ));
    }

    #[test]
    fn primitive_edit_failures_are_partial_and_preserve_cleanup_errors() {
        let error = finish_primitive_edit_mode::<()>(
            Err(BlError::ValueError("operator failed".to_owned())),
            Err(BlError::ValueError("mode exit failed".to_owned())),
        )
        .expect_err("operator and exit failures must fail");

        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(matches!(
                    *primary,
                    BlError::PartialMutation {
                        operation: EDIT_PRIMITIVE_OPERATION,
                        completed_steps: 1,
                        source,
                    } if matches!(&*source, BlError::ValueError(message) if message == "operator failed")
                ));
                assert!(matches!(
                    *cleanup,
                    BlError::ValueError(message) if message == "mode exit failed"
                ));
            }
            other => panic!("expected partial primary and cleanup errors, got {other:?}"),
        }

        assert!(matches!(
            finish_primitive_edit_mode::<()>(
                Ok(()),
                Err(BlError::ValueError("mode exit failed".to_owned()))
            ),
            Err(BlError::PartialMutation {
                operation: EDIT_PRIMITIVE_OPERATION,
                completed_steps: 1,
                source,
            }) if matches!(&*source, BlError::ValueError(message) if message == "mode exit failed")
        ));
    }

    #[test]
    fn primitive_edit_entry_skips_cleanup_for_proven_preflight_failure() {
        let mut cleanup_called = false;
        let error = finish_primitive_edit_entry::<()>(
            Err(BlError::ValueError("no parent".to_owned())),
            || {
                cleanup_called = true;
                Err(BlError::ValueError("mode exit must not run".to_owned()))
            },
        )
        .expect_err("preflight failure must still fail");

        assert!(
            !cleanup_called,
            "proven preflight failure must not trigger cleanup"
        );
        assert!(matches!(
            error,
            BlError::ValueError(message) if message == "no parent"
        ));
    }

    #[test]
    fn primitive_edit_entry_preserves_partial_and_cleanup_diagnostics() {
        let entry = BlError::PartialMutation {
            operation: "object.mode_set",
            completed_steps: 0,
            source: Box::new(BlError::ValueError("Edit entry raised".to_owned())),
        };
        let error = finish_primitive_edit_entry::<()>(Err(entry), || {
            Err(BlError::ValueError("Object cleanup raised".to_owned()))
        })
        .expect_err("uncertain entry must fail");

        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(matches!(
                    primary.as_ref(),
                    BlError::PartialMutation {
                        operation: EDIT_PRIMITIVE_OPERATION,
                        completed_steps: 0,
                        source,
                    } if matches!(
                        source.as_ref(),
                        BlError::PartialMutation {
                            operation: "object.mode_set",
                            completed_steps: 0,
                            source,
                        } if matches!(source.as_ref(), BlError::ValueError(message) if message == "Edit entry raised")
                    )
                ));
                assert!(matches!(
                    cleanup.as_ref(),
                    BlError::ValueError(message) if message == "Object cleanup raised"
                ));
            }
            other => panic!("expected entry and cleanup diagnostics, got {other:?}"),
        }
    }
}
