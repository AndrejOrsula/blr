//! Mesh primitive constructors (ergonomics over `bpy.ops.mesh.primitive_*_add`).
use super::inputs::{MeshPrimitive, PrimitiveFill, PrimitivePlacement, TorusRadii};
use crate::bpy;
use crate::enums::Alignment;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::creation;
use crate::types::objects::object::ObjectExt;
use crate::utils::python_helpers;
use blr_sys::bpy::types::{Mesh, Object, Object_mode};
use pyo3::types::PyDict;
use pyo3::{Bound, intern};
use std::fmt::Display;

/// Whether a mesh primitive operator generates UV coordinates (`calc_uvs`, or
/// `generate_uvs` for the torus).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimitiveUvs {
    /// Generate UV coordinates (`calc_uvs=True` or `generate_uvs=True`).
    Generate,
    /// Skip UV generation (`calc_uvs=False` or `generate_uvs=False`).
    Skip,
}

impl PrimitiveUvs {
    fn from_generate_flag(generate_uvs: bool) -> Self {
        if generate_uvs {
            Self::Generate
        } else {
            Self::Skip
        }
    }
}

/// Builds a keyword dict from string-literal keys.
macro_rules! kw {
    ($py:ident { $($key:literal : $value:expr_2021),* $(,)? }) => {{
        use pyo3::types::PyDictMethods;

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

/// The `blr` budget for the vertices one grid primitive may create, checked against the grid's actual
/// vertex count rather than per axis. Unlike the limits above, Blender declares no such bound.
///
/// Blender 5.2 bounds `x_subdivisions` and `y_subdivisions` at `MESH_ADD_VERTS_MAX` each, and
/// `primitive_grid_add` creates `(x_subdivisions + 1) * (y_subdivisions + 1)` vertices (verified on
/// the pinned runtime: x=3, y=4 creates 20), so the largest pair Blender itself accepts asks for
/// about 10^14 vertices. The budget is 2^20 vertices (for example a 1023 x 1023 grid). Grids at
/// Blender's own per-primitive ceiling of 10,000,000 vertices still complete on Blender 5.2, but
/// their construction peaked at about 9 GiB (a 3161 x 3161 grid, 9,998,244 vertices, in one host
/// measurement); peak memory grows roughly linearly with the vertex count, so the budget keeps one
/// safe call to roughly a tenth of that.
const GRID_VERTICES_MAX: u32 = 1 << 20;

fn invalid_parameter(operation: &str, parameter: &str, reason: impl Display) -> BlError {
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

fn validate_circle(
    vertices: u32,
    radius: f64,
    _fill_type: PrimitiveFill,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_circle_add";
    validate_count(operation, "vertices", vertices, 3, MESH_ADD_VERTS_MAX)?;
    validate_distance(operation, "radius", radius)?;
    validate_transform(operation, location, rotation, scale)
}

#[expect(
    clippy::too_many_arguments,
    reason = "flat parameters mirror the keyword arguments of `bpy.ops.mesh.primitive_*_add`"
)]
fn validate_cone(
    vertices: u32,
    radius1: f64,
    radius2: f64,
    depth: f64,
    _end_fill_type: PrimitiveFill,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_cone_add";
    validate_count(operation, "vertices", vertices, 3, MESH_ADD_VERTS_MAX)?;
    validate_distance(operation, "radius1", radius1)?;
    validate_distance(operation, "radius2", radius2)?;
    validate_distance(operation, "depth", depth)?;
    validate_transform(operation, location, rotation, scale)
}

fn validate_cylinder(
    vertices: u32,
    radius: f64,
    depth: f64,
    _end_fill_type: PrimitiveFill,
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
) -> Result<()> {
    let operation = "primitive_cylinder_add";
    validate_count(operation, "vertices", vertices, 3, MESH_ADD_VERTS_MAX)?;
    validate_distance(operation, "radius", radius)?;
    validate_distance(operation, "depth", depth)?;
    validate_transform(operation, location, rotation, scale)
}

/// Rejects a grid whose actual Blender vertex count exceeds [`GRID_VERTICES_MAX`].
fn validate_grid_vertices(operation: &str, x_subdivisions: u32, y_subdivisions: u32) -> Result<()> {
    let vertices = (u64::from(x_subdivisions) + 1).checked_mul(u64::from(y_subdivisions) + 1);
    if vertices.is_some_and(|vertices| vertices <= u64::from(GRID_VERTICES_MAX)) {
        return Ok(());
    }
    let vertices = vertices.map_or_else(|| format!("more than {}", u64::MAX), |v| v.to_string());
    Err(BlError::ValueError(format!(
        "{operation} parameters 'x_subdivisions' and 'y_subdivisions' would create {vertices} \
         vertices ((x_subdivisions + 1) * (y_subdivisions + 1)), above the grid vertex budget of \
         {GRID_VERTICES_MAX} (got x_subdivisions={x_subdivisions}, \
         y_subdivisions={y_subdivisions})"
    )))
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
    validate_grid_vertices(operation, x_subdivisions, y_subdivisions)?;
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
    radii: TorusRadii,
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
    match radii {
        TorusRadii::MajorMinor {
            major_radius,
            minor_radius,
        } => {
            validate_distance_with_max(operation, "major_radius", major_radius, TORUS_RADIUS_MAX)?;
            validate_distance_with_max(operation, "minor_radius", minor_radius, TORUS_RADIUS_MAX)?;
        }
        TorusRadii::ExteriorInterior {
            exterior_radius,
            interior_radius,
        } => {
            validate_distance_with_max(
                operation,
                "abso_major_rad",
                exterior_radius,
                TORUS_RADIUS_MAX,
            )?;
            validate_distance_with_max(
                operation,
                "abso_minor_rad",
                interior_radius,
                TORUS_RADIUS_MAX,
            )?;
            if exterior_radius < interior_radius {
                return Err(invalid_parameter(
                    operation,
                    "abso_major_rad",
                    format_args!(
                        "must be greater than or equal to abso_minor_rad in EXT_INT mode (got {exterior_radius} < {interior_radius})"
                    ),
                ));
            }
        }
    }
    // Torus has no scale argument in its Blender 5.2 operator. Its AddObjectHelper transform
    // vectors retain FloatVectorProperty's wider float hard bounds.
    validate_transform_with_max(operation, location, rotation, None, TORUS_TRANSFORM_MAX)
}

#[expect(
    clippy::float_cmp,
    reason = "only the exact unit scale is accepted, so identity comparison is the contract"
)]
fn validate_named_primitive_placement(
    primitive: &MeshPrimitive,
    placement: PrimitivePlacement,
) -> Result<()> {
    if matches!(primitive, MeshPrimitive::Torus { .. }) && placement.scale != [1.0; 3] {
        return Err(invalid_parameter(
            "primitive_torus_add",
            "scale",
            "must be [1.0, 1.0, 1.0] because Blender's torus operator has no scale argument",
        ));
    }
    Ok(())
}

/// Validates every input used by a whole-object mesh primitive without dispatching Blender.
///
/// Torus has no operator scale argument, so its requested scale is checked against Blender's
/// finite f32 transform range and applied by the caller after construction. All other variants
/// use the same argument validators as their public constructors.
pub(crate) fn preflight_mesh_primitive(
    primitive: MeshPrimitive,
    placement: PrimitivePlacement,
) -> Result<()> {
    let PrimitivePlacement {
        location,
        rotation,
        scale,
    } = placement;
    match primitive {
        MeshPrimitive::Circle {
            vertices,
            radius,
            fill_type,
            ..
        } => validate_circle(vertices, radius, fill_type, location, rotation, scale),
        MeshPrimitive::Cone {
            vertices,
            radius1,
            radius2,
            depth,
            end_fill_type,
            ..
        } => validate_cone(
            vertices,
            radius1,
            radius2,
            depth,
            end_fill_type,
            location,
            rotation,
            scale,
        ),
        MeshPrimitive::Cube { size, .. } => {
            validate_size("primitive_cube_add", size, location, rotation, scale)
        }
        MeshPrimitive::Cylinder {
            vertices,
            radius,
            depth,
            end_fill_type,
            ..
        } => validate_cylinder(
            vertices,
            radius,
            depth,
            end_fill_type,
            location,
            rotation,
            scale,
        ),
        MeshPrimitive::Grid {
            x_subdivisions,
            y_subdivisions,
            size,
            ..
        } => validate_grid(
            x_subdivisions,
            y_subdivisions,
            size,
            location,
            rotation,
            scale,
        ),
        MeshPrimitive::IcoSphere {
            subdivisions,
            radius,
            ..
        } => validate_ico_sphere(subdivisions, radius, location, rotation, scale),
        MeshPrimitive::Monkey { size, .. } => {
            validate_size("primitive_monkey_add", size, location, rotation, scale)
        }
        MeshPrimitive::Plane { size, .. } => {
            validate_size("primitive_plane_add", size, location, rotation, scale)
        }
        MeshPrimitive::Torus {
            major_segments,
            minor_segments,
            radii,
            ..
        } => {
            validate_torus(major_segments, minor_segments, radii, location, rotation)?;
            validate_transform_with_max(
                "primitive_torus_add",
                [0.0; 3],
                [0.0; 3],
                Some(scale),
                TORUS_TRANSFORM_MAX,
            )
        }
        MeshPrimitive::UvSphere {
            segments,
            ring_count,
            radius,
            ..
        } => validate_uv_sphere(segments, ring_count, radius, location, rotation, scale),
    }
}

const fn torus_radii_operator_args(radii: TorusRadii) -> (&'static str, f64, f64, f64, f64) {
    match radii {
        TorusRadii::MajorMinor {
            major_radius,
            minor_radius,
        } => ("MAJOR_MINOR", major_radius, minor_radius, 1.25, 0.75),
        TorusRadii::ExteriorInterior {
            exterior_radius,
            interior_radius,
        } => ("EXT_INT", 1.0, 0.25, exterior_radius, interior_radius),
    }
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
        BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::PyError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::PrimaryAndValidation { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_) => false,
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
            python_helpers::finish_with_cleanup(Err(partial_primitive_failure(error, 0)), cleanup())
        }
        result => result,
    }
}

fn finish_primitive_edit_mode<T>(operator: Result<T>, exit: Result<()>) -> Result<T> {
    let operator = operator.map_err(|error| partial_primitive_failure(error, 1));
    match (operator, exit) {
        (Ok(_), Err(error)) => Err(partial_primitive_failure(error, 1)),
        (operator, exit) => python_helpers::finish_with_cleanup(operator, exit),
    }
}

/// Dispatches polyhedral and planar `MeshPrimitive` variants to their constructors.
fn dispatch_polyhedral_new_primitive(
    access: SessionAccess<'_, '_>,
    primitive: MeshPrimitive,
    placement: PrimitivePlacement,
) -> Option<Result<Object>> {
    let PrimitivePlacement {
        location,
        rotation,
        scale,
    } = placement;
    match primitive {
        MeshPrimitive::Cube { size, calc_uvs } => Some(Object::try_new_mesh_primitive_cube(
            access,
            size,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        )),
        MeshPrimitive::Grid {
            x_subdivisions,
            y_subdivisions,
            size,
            calc_uvs,
        } => Some(Object::try_new_mesh_primitive_grid(
            access,
            x_subdivisions,
            y_subdivisions,
            size,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        )),
        MeshPrimitive::IcoSphere {
            subdivisions,
            radius,
            calc_uvs,
        } => Some(Object::try_new_mesh_primitive_ico_sphere(
            access,
            subdivisions,
            radius,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        )),
        MeshPrimitive::Monkey { size, calc_uvs } => Some(Object::try_new_mesh_primitive_monkey(
            access,
            size,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        )),
        MeshPrimitive::Plane { size, calc_uvs } => Some(Object::try_new_mesh_primitive_plane(
            access,
            size,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        )),
        _ => None,
    }
}

/// Dispatches curved and revolved `MeshPrimitive` variants to their constructors.
fn dispatch_curved_new_primitive(
    access: SessionAccess<'_, '_>,
    primitive: MeshPrimitive,
    placement: PrimitivePlacement,
) -> Result<Object> {
    let PrimitivePlacement {
        location,
        rotation,
        scale,
    } = placement;
    match primitive {
        MeshPrimitive::Circle {
            vertices,
            radius,
            fill_type,
            calc_uvs,
        } => Object::try_new_mesh_primitive_circle(
            access,
            vertices,
            radius,
            fill_type,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        ),
        MeshPrimitive::Cone {
            vertices,
            radius1,
            radius2,
            depth,
            end_fill_type,
            calc_uvs,
        } => Object::try_new_mesh_primitive_cone(
            access,
            vertices,
            radius1,
            radius2,
            depth,
            end_fill_type,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        ),
        MeshPrimitive::Cylinder {
            vertices,
            radius,
            depth,
            end_fill_type,
            calc_uvs,
        } => Object::try_new_mesh_primitive_cylinder(
            access,
            vertices,
            radius,
            depth,
            end_fill_type,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        ),
        MeshPrimitive::Torus {
            major_segments,
            minor_segments,
            radii,
            generate_uvs,
        } => Object::try_new_mesh_primitive_torus(
            access,
            location,
            rotation,
            major_segments,
            minor_segments,
            radii,
            PrimitiveUvs::from_generate_flag(generate_uvs),
        ),
        MeshPrimitive::UvSphere {
            segments,
            ring_count,
            radius,
            calc_uvs,
        } => Object::try_new_mesh_primitive_uv_sphere(
            access,
            segments,
            ring_count,
            radius,
            PrimitiveUvs::from_generate_flag(calc_uvs),
            location,
            rotation,
            scale,
        ),
        MeshPrimitive::Cube { .. }
        | MeshPrimitive::Grid { .. }
        | MeshPrimitive::IcoSphere { .. }
        | MeshPrimitive::Monkey { .. }
        | MeshPrimitive::Plane { .. } => {
            unreachable!("polyhedral primitives are dispatched before curved primitives")
        }
    }
}

/// Validates placement and dispatches a named `MeshPrimitive` to its constructor.
fn dispatch_new_primitive(
    access: SessionAccess<'_, '_>,
    primitive: MeshPrimitive,
    placement: PrimitivePlacement,
) -> Result<Object> {
    validate_named_primitive_placement(&primitive, placement)?;
    if let Some(result) = dispatch_polyhedral_new_primitive(access, primitive, placement) {
        return result;
    }
    dispatch_curved_new_primitive(access, primitive, placement)
}

/// Constructs new objects from mesh primitives (each leaves the new object active).
///
/// Numeric and enum arguments are checked against Blender 5.2's operator bounds before changing
/// mode or creating a data-block.
#[expect(
    clippy::too_many_arguments,
    reason = "flat parameters mirror the keyword arguments of `bpy.ops.mesh.primitive_*_add`"
)]
pub trait ObjectPrimitivesExt: Sized {
    /// Creates a mesh object from one named primitive and its shared placement.
    ///
    /// Primitive operators use world alignment, and rotation uses Euler XYZ radians. Numeric
    /// inputs are validated before Blender state changes.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `primitive` is a torus and `placement.scale` is not
    /// `[1.0; 3]`, because Blender's torus operator has no scale argument; otherwise returns the
    /// errors of the matching `try_new_mesh_primitive_*` constructor.
    fn try_new_mesh_primitive(
        access: SessionAccess<'_, '_>,
        primitive: MeshPrimitive,
        placement: PrimitivePlacement,
    ) -> Result<Object> {
        dispatch_new_primitive(access, primitive, placement)
    }

    /// Creates a new circle mesh object (`mesh.primitive_circle_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `vertices` is outside
    /// `3..=10_000_000` or `radius` is non-finite, negative, or above Blender's object-add limit
    /// (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale` component is non-finite
    /// or its magnitude exceeds that limit. Errors from forcing the active object back to Object
    /// mode are propagated. If the operator fails, or the new active object cannot be resolved or
    /// is not a new object, the error is [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_circle(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new cone mesh object (`mesh.primitive_cone_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `vertices` is outside
    /// `3..=10_000_000`, `radius1`, `radius2`, or `depth` is non-finite, negative, or above
    /// Blender's object-add limit (`1e12` rounded to `f32`), or a `location`, `rotation`, or
    /// `scale` component is non-finite or its magnitude exceeds that limit. Errors from forcing the
    /// active object back to Object mode are propagated. If the operator fails, or the new active
    /// object cannot be resolved or is not a new object, the error is [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_cone(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius1: f64,
        radius2: f64,
        depth: f64,
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new cube mesh object (`mesh.primitive_cube_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `size` is non-finite,
    /// negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a `location`,
    /// `rotation`, or `scale` component is non-finite or its magnitude exceeds that limit. Errors
    /// from forcing the active object back to Object mode are propagated. If the operator fails, or
    /// the new active object cannot be resolved or is not a new object, the error is
    /// [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_cube(
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new cylinder mesh object (`mesh.primitive_cylinder_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `vertices` is outside
    /// `3..=10_000_000`, `radius` or `depth` is non-finite, negative, or above Blender's object-add
    /// limit (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale` component is
    /// non-finite or its magnitude exceeds that limit. Errors from forcing the active object back
    /// to Object mode are propagated. If the operator fails, or the new active object cannot be
    /// resolved or is not a new object, the error is [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_cylinder(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new grid mesh object (`mesh.primitive_grid_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `x_subdivisions` or
    /// `y_subdivisions` is outside `1..=10_000_000`, the grid's vertex count
    /// `(x_subdivisions + 1) * (y_subdivisions + 1)` exceeds the 1,048,576-vertex (2^20) grid
    /// budget, which bounds Blender's construction memory well below the several GiB a grid near
    /// Blender's own 10,000,000-vertex limit needs (for a denser surface, place several grids
    /// within the budget or add a subdivision modifier and size its levels for the host), `size` is
    /// non-finite, negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a
    /// `location`, `rotation`, or `scale` component is non-finite or its magnitude exceeds that
    /// limit. Errors from forcing the active object back to Object mode are propagated. If the
    /// operator fails, or the new active object cannot be resolved or is not a new object, the
    /// error is [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_grid(
        access: SessionAccess<'_, '_>,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new icosphere mesh object (`mesh.primitive_ico_sphere_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `subdivisions` is
    /// outside `1..=10`, `radius` is non-finite, negative, or above Blender's object-add limit
    /// (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale` component is non-finite
    /// or its magnitude exceeds that limit. Errors from forcing the active object back to Object
    /// mode are propagated. If the operator fails, or the new active object cannot be resolved or
    /// is not a new object, the error is [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_ico_sphere(
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new Suzanne (monkey) mesh object (`mesh.primitive_monkey_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `size` is non-finite,
    /// negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a `location`,
    /// `rotation`, or `scale` component is non-finite or its magnitude exceeds that limit. Errors
    /// from forcing the active object back to Object mode are propagated. If the operator fails, or
    /// the new active object cannot be resolved or is not a new object, the error is
    /// [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_monkey(
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new plane mesh object (`mesh.primitive_plane_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `size` is non-finite,
    /// negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a `location`,
    /// `rotation`, or `scale` component is non-finite or its magnitude exceeds that limit. Errors
    /// from forcing the active object back to Object mode are propagated. If the operator fails, or
    /// the new active object cannot be resolved or is not a new object, the error is
    /// [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_plane(
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new torus mesh object (`mesh.primitive_torus_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `major_segments` or
    /// `minor_segments` is outside `3..=256`, a radius in `radii` is non-finite, negative, or above
    /// `10_000`, the exterior radius is smaller than the interior radius, or a `location` or
    /// `rotation` component is non-finite or its magnitude exceeds `f32::MAX`. Errors from forcing
    /// the active object back to Object mode are propagated. If the operator fails, or the new
    /// active object cannot be resolved or is not a new object, the error is
    /// [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_torus(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
        major_segments: u32,
        minor_segments: u32,
        radii: TorusRadii,
        uvs: PrimitiveUvs,
    ) -> Result<Object>;
    /// Creates a new UV sphere mesh object (`mesh.primitive_uv_sphere_add`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `segments` or
    /// `ring_count` is outside `3..=100_000`, `radius` is non-finite, negative, or above Blender's
    /// object-add limit (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale`
    /// component is non-finite or its magnitude exceeds that limit. Errors from forcing the active
    /// object back to Object mode are propagated. If the operator fails, or the new active object
    /// cannot be resolved or is not a new object, the error is [`BlError::PartialMutation`].
    fn try_new_mesh_primitive_uv_sphere(
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
}

impl ObjectPrimitivesExt for Object {
    fn try_new_mesh_primitive_circle(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_circle(vertices, radius, fill_type, location, rotation, scale)?;
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "fill_type": fill_type.as_rna_value(),
            "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_circle_add", &kwargs)
    }

    fn try_new_mesh_primitive_cone(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius1: f64,
        radius2: f64,
        depth: f64,
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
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
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius1": radius1, "radius2": radius2, "depth": depth,
            "end_fill_type": end_fill_type.as_rna_value(), "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_cone_add", &kwargs)
    }

    fn try_new_mesh_primitive_cube(
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_size("primitive_cube_add", size, location, rotation, scale)?;
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_cube_add", &kwargs)
    }

    fn try_new_mesh_primitive_cylinder(
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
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
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "depth": depth, "end_fill_type": end_fill_type.as_rna_value(),
            "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_cylinder_add", &kwargs)
    }

    fn try_new_mesh_primitive_grid(
        access: SessionAccess<'_, '_>,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        uvs: PrimitiveUvs,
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
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "x_subdivisions": x_subdivisions, "y_subdivisions": y_subdivisions, "size": size,
            "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_grid_add", &kwargs)
    }

    fn try_new_mesh_primitive_ico_sphere(
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_ico_sphere(subdivisions, radius, location, rotation, scale)?;
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "subdivisions": subdivisions, "radius": radius, "calc_uvs": uvs == PrimitiveUvs::Generate,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_ico_sphere_add", &kwargs)
    }

    fn try_new_mesh_primitive_monkey(
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_size("primitive_monkey_add", size, location, rotation, scale)?;
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_monkey_add", &kwargs)
    }

    fn try_new_mesh_primitive_plane(
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_size("primitive_plane_add", size, location, rotation, scale)?;
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_plane_add", &kwargs)
    }

    fn try_new_mesh_primitive_torus(
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
        major_segments: u32,
        minor_segments: u32,
        radii: TorusRadii,
        uvs: PrimitiveUvs,
    ) -> Result<Object> {
        validate_torus(major_segments, minor_segments, radii, location, rotation)?;
        let (mode, major_radius, minor_radius, abso_major_rad, abso_minor_rad) =
            torus_radii_operator_args(radii);
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "align": Alignment::World, "location": location, "rotation": rotation,
            "major_segments": major_segments, "minor_segments": minor_segments, "mode": mode,
            "major_radius": major_radius, "minor_radius": minor_radius,
            "abso_major_rad": abso_major_rad, "abso_minor_rad": abso_minor_rad,
            "generate_uvs": uvs == PrimitiveUvs::Generate,
        });
        creation::operator_created_object(access, "mesh", "primitive_torus_add", &kwargs)
    }

    fn try_new_mesh_primitive_uv_sphere(
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        validate_uv_sphere(segments, ring_count, radius, location, rotation, scale)?;
        Self::force_object_mode(access)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "segments": segments, "ring_count": ring_count, "radius": radius, "calc_uvs": uvs == PrimitiveUvs::Generate,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        creation::operator_created_object(access, "mesh", "primitive_uv_sphere_add", &kwargs)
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
    use crate::types::objects::mesh::MeshExt;
    use blr_sys::bpy::types::IDMethods;

    let py = access.checked_python()?;
    let document_epoch = access.temp_override_epoch()?;
    // Resolve the parent object before entering edit mode so we can exit it unconditionally.
    let Some(parent) = mesh.find_parent_object(access)? else {
        let name = mesh.name(py)?;
        return Err(BlError::ValueError(format!(
            "Mesh '{name}' has no parent object"
        )));
    };
    let entry = mesh.set_edit_mode(access);
    if let Err(integrity) = access.ensure_document_epoch(document_epoch) {
        return match entry {
            Ok(()) => Err(partial_primitive_failure(integrity, 0)),
            Err(primary) => python_helpers::finish_with_cleanup(
                Err(partial_primitive_failure(primary, 0)),
                Err(integrity),
            ),
        };
    }
    if let Err(error) = entry {
        return finish_primitive_edit_entry(Err(error), || {
            ObjectExt::set_mode(&parent, access, Object_mode::Object)
        });
    }
    let result: Result<()> = bpy::ops_call(py, "mesh", op, kwargs).map(|_| ());
    if let Err(integrity) = access.ensure_document_epoch(document_epoch) {
        return match result {
            Ok(()) => Err(partial_primitive_failure(integrity, 1)),
            Err(primary) => python_helpers::finish_with_cleanup(
                Err(partial_primitive_failure(primary, 1)),
                Err(integrity),
            ),
        };
    }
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
#[expect(
    clippy::too_many_arguments,
    reason = "flat parameters mirror the keyword arguments of `bpy.ops.mesh.primitive_*_add`"
)]
pub trait MeshPrimitivesExt: Sized {
    /// Appends a named primitive to this mesh using the supplied placement.
    ///
    /// Primitive operators use world alignment, and placement rotation is expressed as Euler XYZ
    /// radians. Numeric inputs are checked against Blender 5.2's operator bounds before the
    /// receiver changes mode.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `primitive` is a torus and `placement.scale` is not
    /// `[1.0; 3]`, because Blender's torus operator has no scale argument; otherwise returns the
    /// errors of the matching `add_primitive_*` method.
    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive match arm forwards each primitive variant to its method"
    )]
    fn add_primitive(
        &self,
        access: SessionAccess<'_, '_>,
        primitive: MeshPrimitive,
        placement: PrimitivePlacement,
    ) -> Result<()> {
        validate_named_primitive_placement(&primitive, placement)?;
        let PrimitivePlacement {
            location,
            rotation,
            scale,
        } = placement;
        match primitive {
            MeshPrimitive::Circle {
                vertices,
                radius,
                fill_type,
                calc_uvs,
            } => self.add_primitive_circle(
                access,
                vertices,
                radius,
                fill_type,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::Cone {
                vertices,
                radius1,
                radius2,
                depth,
                end_fill_type,
                calc_uvs,
            } => self.add_primitive_cone(
                access,
                vertices,
                radius1,
                radius2,
                depth,
                end_fill_type,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::Cube { size, calc_uvs } => self.add_primitive_cube(
                access,
                size,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::Cylinder {
                vertices,
                radius,
                depth,
                end_fill_type,
                calc_uvs,
            } => self.add_primitive_cylinder(
                access,
                vertices,
                radius,
                depth,
                end_fill_type,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::Grid {
                x_subdivisions,
                y_subdivisions,
                size,
                calc_uvs,
            } => self.add_primitive_grid(
                access,
                x_subdivisions,
                y_subdivisions,
                size,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::IcoSphere {
                subdivisions,
                radius,
                calc_uvs,
            } => self.add_primitive_ico_sphere(
                access,
                subdivisions,
                radius,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::Monkey { size, calc_uvs } => self.add_primitive_monkey(
                access,
                size,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::Plane { size, calc_uvs } => self.add_primitive_plane(
                access,
                size,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
            MeshPrimitive::Torus {
                major_segments,
                minor_segments,
                radii,
                generate_uvs,
            } => self.add_primitive_torus(
                access,
                location,
                rotation,
                major_segments,
                minor_segments,
                radii,
                PrimitiveUvs::from_generate_flag(generate_uvs),
            ),
            MeshPrimitive::UvSphere {
                segments,
                ring_count,
                radius,
                calc_uvs,
            } => self.add_primitive_uv_sphere(
                access,
                segments,
                ring_count,
                radius,
                PrimitiveUvs::from_generate_flag(calc_uvs),
                location,
                rotation,
                scale,
            ),
        }
    }

    /// Adds a circle primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `vertices` is outside
    /// `3..=10_000_000` or `radius` is non-finite, negative, or above Blender's object-add limit
    /// (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale` component is non-finite
    /// or its magnitude exceeds that limit. Returns [`BlError::ValueError`] if this mesh has no
    /// parent object visible in the current view layer, and propagates Edit-mode entry errors; an
    /// uncertain entry becomes [`BlError::PartialMutation`] after an Object-mode cleanup attempt.
    /// Once Edit mode is entered, an operator or mode-exit failure is [`BlError::PartialMutation`],
    /// retaining both diagnostics when both fail.
    fn add_primitive_circle(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a cone primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `vertices` is outside
    /// `3..=10_000_000`, `radius1`, `radius2`, or `depth` is non-finite, negative, or above
    /// Blender's object-add limit (`1e12` rounded to `f32`), or a `location`, `rotation`, or
    /// `scale` component is non-finite or its magnitude exceeds that limit. Returns
    /// [`BlError::ValueError`] if this mesh has no parent object visible in the current view layer,
    /// and propagates Edit-mode entry errors; an uncertain entry becomes
    /// [`BlError::PartialMutation`] after an Object-mode cleanup attempt. Once Edit mode is
    /// entered, an operator or mode-exit failure is [`BlError::PartialMutation`], retaining both
    /// diagnostics when both fail.
    fn add_primitive_cone(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius1: f64,
        radius2: f64,
        depth: f64,
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a cube primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `size` is non-finite,
    /// negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a `location`,
    /// `rotation`, or `scale` component is non-finite or its magnitude exceeds that limit. Returns
    /// [`BlError::ValueError`] if this mesh has no parent object visible in the current view layer,
    /// and propagates Edit-mode entry errors; an uncertain entry becomes
    /// [`BlError::PartialMutation`] after an Object-mode cleanup attempt. Once Edit mode is
    /// entered, an operator or mode-exit failure is [`BlError::PartialMutation`], retaining both
    /// diagnostics when both fail.
    fn add_primitive_cube(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a cylinder primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `vertices` is outside
    /// `3..=10_000_000`, `radius` or `depth` is non-finite, negative, or above Blender's object-add
    /// limit (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale` component is
    /// non-finite or its magnitude exceeds that limit. Returns [`BlError::ValueError`] if this mesh
    /// has no parent object visible in the current view layer, and propagates Edit-mode entry
    /// errors; an uncertain entry becomes [`BlError::PartialMutation`] after an Object-mode cleanup
    /// attempt. Once Edit mode is entered, an operator or mode-exit failure is
    /// [`BlError::PartialMutation`], retaining both diagnostics when both fail.
    fn add_primitive_cylinder(
        &self,
        access: SessionAccess<'_, '_>,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a grid primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `x_subdivisions` or
    /// `y_subdivisions` is outside `1..=10_000_000`, the grid's vertex count
    /// `(x_subdivisions + 1) * (y_subdivisions + 1)` exceeds the 1,048,576-vertex (2^20) grid
    /// budget, which bounds Blender's construction memory well below the several GiB a grid near
    /// Blender's own 10,000,000-vertex limit needs (for a denser surface, place several grids
    /// within the budget or add a subdivision modifier and size its levels for the host), `size` is
    /// non-finite, negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a
    /// `location`, `rotation`, or `scale` component is non-finite or its magnitude exceeds that
    /// limit. Returns [`BlError::ValueError`] if this mesh has no parent object visible in the
    /// current view layer, and propagates Edit-mode entry errors; an uncertain entry becomes
    /// [`BlError::PartialMutation`] after an Object-mode cleanup attempt. Once Edit mode is
    /// entered, an operator or mode-exit failure is [`BlError::PartialMutation`], retaining both
    /// diagnostics when both fail.
    fn add_primitive_grid(
        &self,
        access: SessionAccess<'_, '_>,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds an icosphere primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `subdivisions` is
    /// outside `1..=10`, `radius` is non-finite, negative, or above Blender's object-add limit
    /// (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale` component is non-finite
    /// or its magnitude exceeds that limit. Returns [`BlError::ValueError`] if this mesh has no
    /// parent object visible in the current view layer, and propagates Edit-mode entry errors; an
    /// uncertain entry becomes [`BlError::PartialMutation`] after an Object-mode cleanup attempt.
    /// Once Edit mode is entered, an operator or mode-exit failure is [`BlError::PartialMutation`],
    /// retaining both diagnostics when both fail.
    fn add_primitive_ico_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a Suzanne (monkey) primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `size` is non-finite,
    /// negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a `location`,
    /// `rotation`, or `scale` component is non-finite or its magnitude exceeds that limit. Returns
    /// [`BlError::ValueError`] if this mesh has no parent object visible in the current view layer,
    /// and propagates Edit-mode entry errors; an uncertain entry becomes
    /// [`BlError::PartialMutation`] after an Object-mode cleanup attempt. Once Edit mode is
    /// entered, an operator or mode-exit failure is [`BlError::PartialMutation`], retaining both
    /// diagnostics when both fail.
    fn add_primitive_monkey(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a plane primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `size` is non-finite,
    /// negative, or above Blender's object-add limit (`1e12` rounded to `f32`), or a `location`,
    /// `rotation`, or `scale` component is non-finite or its magnitude exceeds that limit. Returns
    /// [`BlError::ValueError`] if this mesh has no parent object visible in the current view layer,
    /// and propagates Edit-mode entry errors; an uncertain entry becomes
    /// [`BlError::PartialMutation`] after an Object-mode cleanup attempt. Once Edit mode is
    /// entered, an operator or mode-exit failure is [`BlError::PartialMutation`], retaining both
    /// diagnostics when both fail.
    fn add_primitive_plane(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a torus primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `major_segments` or
    /// `minor_segments` is outside `3..=256`, a radius in `radii` is non-finite, negative, or above
    /// `10_000`, the exterior radius is smaller than the interior radius, or a `location` or
    /// `rotation` component is non-finite or its magnitude exceeds `f32::MAX`. Returns
    /// [`BlError::ValueError`] if this mesh has no parent object visible in the current view layer,
    /// and propagates Edit-mode entry errors; an uncertain entry becomes
    /// [`BlError::PartialMutation`] after an Object-mode cleanup attempt. Once Edit mode is
    /// entered, an operator or mode-exit failure is [`BlError::PartialMutation`], retaining both
    /// diagnostics when both fail.
    fn add_primitive_torus(
        &self,
        access: SessionAccess<'_, '_>,
        location: [f64; 3],
        rotation: [f64; 3],
        major_segments: u32,
        minor_segments: u32,
        radii: TorusRadii,
        uvs: PrimitiveUvs,
    ) -> Result<()>;
    /// Adds a UV sphere primitive to this mesh, entering the parent object's edit mode first.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender state changes if `segments` or
    /// `ring_count` is outside `3..=100_000`, `radius` is non-finite, negative, or above Blender's
    /// object-add limit (`1e12` rounded to `f32`), or a `location`, `rotation`, or `scale`
    /// component is non-finite or its magnitude exceeds that limit. Returns [`BlError::ValueError`]
    /// if this mesh has no parent object visible in the current view layer, and propagates
    /// Edit-mode entry errors; an uncertain entry becomes [`BlError::PartialMutation`] after an
    /// Object-mode cleanup attempt. Once Edit mode is entered, an operator or mode-exit failure is
    /// [`BlError::PartialMutation`], retaining both diagnostics when both fail.
    fn add_primitive_uv_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        uvs: PrimitiveUvs,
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
        fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_circle(vertices, radius, fill_type, location, rotation, scale)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "fill_type": fill_type.as_rna_value(),
            "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false, "align": Alignment::World,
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
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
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
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius1": radius1, "radius2": radius2, "depth": depth,
            "end_fill_type": end_fill_type.as_rna_value(), "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_cone_add", &kwargs)
    }

    fn add_primitive_cube(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_size("primitive_cube_add", size, location, rotation, scale)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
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
        end_fill_type: PrimitiveFill,
        uvs: PrimitiveUvs,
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
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "depth": depth, "end_fill_type": end_fill_type.as_rna_value(),
            "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false, "align": Alignment::World,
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
        uvs: PrimitiveUvs,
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
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "x_subdivisions": x_subdivisions, "y_subdivisions": y_subdivisions, "size": size,
            "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_grid_add", &kwargs)
    }

    fn add_primitive_ico_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        subdivisions: u32,
        radius: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_ico_sphere(subdivisions, radius, location, rotation, scale)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "subdivisions": subdivisions, "radius": radius, "calc_uvs": uvs == PrimitiveUvs::Generate,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_ico_sphere_add", &kwargs)
    }

    fn add_primitive_monkey(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_size("primitive_monkey_add", size, location, rotation, scale)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        add_primitive_in_edit_mode(self, access, "primitive_monkey_add", &kwargs)
    }

    fn add_primitive_plane(
        &self,
        access: SessionAccess<'_, '_>,
        size: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_size("primitive_plane_add", size, location, rotation, scale)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": uvs == PrimitiveUvs::Generate, "enter_editmode": false,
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
        radii: TorusRadii,
        uvs: PrimitiveUvs,
    ) -> Result<()> {
        validate_torus(major_segments, minor_segments, radii, location, rotation)?;
        let (mode, major_radius, minor_radius, abso_major_rad, abso_minor_rad) =
            torus_radii_operator_args(radii);
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "align": Alignment::World, "location": location, "rotation": rotation,
            "major_segments": major_segments, "minor_segments": minor_segments, "mode": mode,
            "major_radius": major_radius, "minor_radius": minor_radius,
            "abso_major_rad": abso_major_rad, "abso_minor_rad": abso_minor_rad,
            "generate_uvs": uvs == PrimitiveUvs::Generate,
        });
        add_primitive_in_edit_mode(self, access, "primitive_torus_add", &kwargs)
    }

    fn add_primitive_uv_sphere(
        &self,
        access: SessionAccess<'_, '_>,
        segments: u32,
        ring_count: u32,
        radius: f64,
        uvs: PrimitiveUvs,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        validate_uv_sphere(segments, ring_count, radius, location, rotation, scale)?;
        let py = access.checked_python()?;
        let kwargs = kw!(py {
            "segments": segments, "ring_count": ring_count, "radius": radius, "calc_uvs": uvs == PrimitiveUvs::Generate,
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
    fn named_torus_requires_unit_scale_before_dispatch() {
        let torus = MeshPrimitive::Torus {
            major_segments: 12,
            minor_segments: 6,
            radii: TorusRadii::MajorMinor {
                major_radius: 1.0,
                minor_radius: 0.25,
            },
            generate_uvs: true,
        };
        assert!(
            validate_named_primitive_placement(&torus, PrimitivePlacement::default()).is_ok(),
            "default torus placement must be accepted"
        );
        for scale in [[2.0, 1.0, 1.0], [f64::NAN, 1.0, 1.0], [0.0; 3]] {
            assert!(
                matches!(
                    validate_named_primitive_placement(
                        &torus,
                        PrimitivePlacement {
                            scale,
                            ..PrimitivePlacement::default()
                        }
                    ),
                    Err(BlError::ValueError(message)) if message.contains("scale")
                ),
                "named torus placement must reject non-unit scale"
            );
        }
    }

    #[test]
    fn grid_bounds_its_actual_vertex_count_by_the_documented_budget() {
        // Blender 5.2 creates `(x_subdivisions + 1) * (y_subdivisions + 1)` grid vertices (the
        // live `scene_recipe` test pins x=3, y=4 to 20); the documented budget is 1,048,576.
        let grid = |x, y| validate_grid(x, y, 2.0, [0.0; 3], [0.0; 3], [1.0; 3]);
        assert_eq!(GRID_VERTICES_MAX, 1_048_576);
        for (x, y) in [
            (1, 1),
            (524_287, 1),
            (1, 524_287),
            (262_143, 3),
            (1023, 1023),
        ] {
            assert!(
                grid(x, y).is_ok(),
                "a grid of at most 1,048,576 vertices must be accepted (x={x}, y={y})"
            );
        }
        for (x, y, vertices) in [
            (524_288, 1, 1_048_578_u64),
            (1, 524_288, 1_048_578),
            (1024, 1023, 1_049_600),
            // The former 10,000,000-vertex budget admitted this grid at about 9 GiB peak.
            (3161, 3161, 9_998_244),
            (5_000_000, 1, 10_000_002),
            (MESH_ADD_VERTS_MAX, MESH_ADD_VERTS_MAX, 100_000_020_000_001),
        ] {
            assert!(
                matches!(
                    grid(x, y),
                    Err(BlError::ValueError(message))
                        if message.contains("x_subdivisions")
                            && message.contains("y_subdivisions")
                            && message.contains(&format!("{vertices} vertices"))
                            && message.contains("budget of 1048576")
                ),
                "a grid above the vertex budget must be rejected (x={x}, y={y})"
            );
        }
        // Each axis keeps Blender's own property bound and its per-parameter diagnostic.
        assert!(
            matches!(
                grid(MESH_ADD_VERTS_MAX + 1, 1),
                Err(BlError::ValueError(message))
                    if message.contains("'x_subdivisions' must be in the range 1..=10000000")
            ),
            "grid x subdivisions must respect the blender property bound"
        );
        assert!(
            matches!(
                grid(1, 0),
                Err(BlError::ValueError(message))
                    if message.contains("'y_subdivisions' must be in the range 1..=10000000")
            ),
            "grid y subdivisions must respect the blender property bound"
        );
        // Whole-primitive preflight (the scene-recipe path) applies the same budget.
        assert!(
            matches!(
                preflight_mesh_primitive(
                    MeshPrimitive::Grid {
                        x_subdivisions: 524_288,
                        y_subdivisions: 1,
                        size: 1.0,
                        calc_uvs: false,
                    },
                    PrimitivePlacement::default(),
                ),
                Err(BlError::ValueError(message)) if message.contains("vertex budget")
            ),
            "grid preflight must enforce the vertex budget"
        );
    }

    #[test]
    fn whole_primitive_preflight_checks_all_operator_inputs() {
        let valid = PrimitivePlacement::default();
        assert!(
            preflight_mesh_primitive(
                MeshPrimitive::Cube {
                    size: 1.0,
                    calc_uvs: true,
                },
                valid,
            )
            .is_ok(),
            "valid cube preflight inputs must be accepted"
        );
        assert!(
            matches!(
                preflight_mesh_primitive(
                    MeshPrimitive::Cube {
                        size: f64::NAN,
                        calc_uvs: true,
                    },
                    valid,
                ),
                Err(BlError::ValueError(message)) if message.contains("size")
            ),
            "cube preflight must reject a non-finite size"
        );
        assert!(
            matches!(
                preflight_mesh_primitive(
                    MeshPrimitive::Grid {
                        x_subdivisions: 0,
                        y_subdivisions: 2,
                        size: 1.0,
                        calc_uvs: true,
                    },
                    valid,
                ),
                Err(BlError::ValueError(message)) if message.contains("x_subdivisions")
            ),
            "grid preflight must reject invalid x subdivisions"
        );
    }

    #[test]
    fn recipe_torus_preflight_accepts_requested_scale_then_checks_representability() {
        let torus = MeshPrimitive::Torus {
            major_segments: 16,
            minor_segments: 8,
            radii: TorusRadii::MajorMinor {
                major_radius: 1.0,
                minor_radius: 0.25,
            },
            generate_uvs: true,
        };
        assert!(
            preflight_mesh_primitive(
                torus,
                PrimitivePlacement {
                    scale: [2.0, 0.5, -1.25],
                    ..PrimitivePlacement::default()
                },
            )
            .is_ok(),
            "torus preflight must accept a representable requested scale"
        );
        assert!(
            matches!(
                preflight_mesh_primitive(
                    torus,
                    PrimitivePlacement {
                        scale: [f64::MAX, 1.0, 1.0],
                        ..PrimitivePlacement::default()
                    },
                ),
                Err(BlError::ValueError(message)) if message.contains("scale")
            ),
            "torus preflight must reject an unrepresentable scale"
        );
    }

    #[test]
    fn named_torus_dispatch_supplies_valid_inactive_radius_pair() {
        assert_eq!(PrimitiveFill::Nothing.as_rna_value(), "NOTHING");
        assert_eq!(PrimitiveFill::Ngon.as_rna_value(), "NGON");
        assert_eq!(PrimitiveFill::TriFan.as_rna_value(), "TRIFAN");
        assert_eq!(
            torus_radii_operator_args(TorusRadii::MajorMinor {
                major_radius: 1.0,
                minor_radius: 0.25,
            }),
            ("MAJOR_MINOR", 1.0, 0.25, 1.25, 0.75)
        );
        assert_eq!(
            torus_radii_operator_args(TorusRadii::ExteriorInterior {
                exterior_radius: 1.25,
                interior_radius: 0.75,
            }),
            ("EXT_INT", 1.0, 0.25, 1.25, 0.75)
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "boundary checks for every primitive limit read clearest as one table of asserts"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "the constant must equal Blender's f32-rounded limit bit for bit"
    )]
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
            .is_ok(),
            "maximum cube size and transforms must be accepted"
        );
        assert!(
            matches!(
                validate_size(
                    "primitive_cube_add",
                    1.0e12,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("size")
            ),
            "cube size above the blender limit must be rejected"
        );
        assert!(
            matches!(
                validate_size(
                    "primitive_cube_add",
                    object_transform_next,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("size")
            ),
            "cube size above the representable limit must be rejected"
        );
        assert!(
            matches!(
                validate_size(
                    "primitive_cube_add",
                    1.0,
                    [object_transform_next; 3],
                    [0.0; 3],
                    [1.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("location")
            ),
            "cube location above the representable limit must be rejected"
        );
        assert!(
            matches!(
                validate_size(
                    "primitive_cube_add",
                    1.0,
                    [0.0; 3],
                    [object_transform_next; 3],
                    [1.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("rotation")
            ),
            "cube rotation above the representable limit must be rejected"
        );
        assert!(
            matches!(
                validate_size(
                    "primitive_cube_add",
                    1.0,
                    [0.0; 3],
                    [0.0; 3],
                    [object_transform_next; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("scale")
            ),
            "cube scale above the representable limit must be rejected"
        );

        assert!(
            validate_torus(
                256,
                256,
                TorusRadii::MajorMinor {
                    major_radius: 10_000.0,
                    minor_radius: 10_000.0
                },
                [TORUS_TRANSFORM_MAX; 3],
                [-TORUS_TRANSFORM_MAX; 3]
            )
            .is_ok(),
            "maximum torus transforms and radii must be accepted"
        );
        assert!(
            matches!(
                validate_torus(
                    256,
                    256,
                    TorusRadii::MajorMinor { major_radius: 10_000.0, minor_radius: 10_000.0 },
                    [torus_transform_next; 3],
                    [0.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("location")
            ),
            "torus location above the representable limit must be rejected"
        );
        assert!(
            matches!(
                validate_torus(
                    256,
                    256,
                    TorusRadii::MajorMinor { major_radius: 10_000.0, minor_radius: 10_000.0 },
                    [0.0; 3],
                    [torus_transform_next; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("rotation")
            ),
            "torus rotation above the representable limit must be rejected"
        );
        assert!(
            matches!(
                validate_torus(
                    256,
                    256,
                    TorusRadii::MajorMinor { major_radius: torus_radius_next, minor_radius: 0.25 },
                    [0.0; 3],
                    [0.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("major_radius")
            ),
            "torus major radius above the limit must be rejected"
        );

        assert!(
            validate_circle(3, 0.0, PrimitiveFill::Nothing, [0.0; 3], [0.0; 3], [0.0; 3]).is_ok(),
            "circle with three vertices and zero radius must be accepted"
        );
        assert!(
            validate_circle(
                MESH_ADD_VERTS_MAX,
                1.0,
                PrimitiveFill::Nothing,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            )
            .is_ok(),
            "circle at the maximum vertex count must be accepted"
        );
        assert!(
            validate_circle(
                MESH_ADD_VERTS_MAX - 1,
                1.0,
                PrimitiveFill::Nothing,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3]
            )
            .is_ok(),
            "circle below the maximum vertex count must be accepted"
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
            .is_ok(),
            "uv sphere at maximum segment counts must be accepted"
        );
        assert!(
            matches!(
                validate_uv_sphere(
                    UV_SPHERE_SEGMENTS_MAX + 1,
                    UV_SPHERE_SEGMENTS_MAX,
                    1.0,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("segments")
            ),
            "uv sphere above the segment limit must be rejected"
        );
        assert!(
            matches!(
                validate_circle(2, 1.0, PrimitiveFill::Nothing, [0.0; 3], [0.0; 3], [1.0; 3]),
                Err(BlError::ValueError(message)) if message.contains("vertices")
            ),
            "circle below the minimum vertex count must be rejected"
        );
        assert!(
            matches!(
                validate_circle(3, f64::NAN, PrimitiveFill::Nothing, [0.0; 3], [0.0; 3], [1.0; 3]),
                Err(BlError::ValueError(message)) if message.contains("radius")
            ),
            "circle with a non-finite radius must be rejected"
        );
        assert!(
            matches!(
                validate_torus(
                    2,
                    3,
                    TorusRadii::MajorMinor { major_radius: 1.0, minor_radius: 0.25 },
                    [0.0; 3],
                    [0.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("major_segments")
            ),
            "torus below the major segment minimum must be rejected"
        );
        assert!(
            matches!(
                validate_torus(
                    257,
                    3,
                    TorusRadii::MajorMinor { major_radius: 1.0, minor_radius: 0.25 },
                    [0.0; 3],
                    [0.0; 3]
                ),
                Err(BlError::ValueError(message)) if message.contains("major_segments")
            ),
            "torus above the major segment maximum must be rejected"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "inline case tables for every numeric field and transform keep coverage auditable"
    )]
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
                |value| {
                    validate_circle(
                        value,
                        1.0,
                        PrimitiveFill::Nothing,
                        [0.0; 3],
                        [0.0; 3],
                        [1.0; 3],
                    )
                },
            ),
            (
                "cone vertices",
                "vertices",
                3,
                MESH_ADD_VERTS_MAX,
                |value| {
                    validate_cone(
                        value,
                        1.0,
                        0.5,
                        2.0,
                        PrimitiveFill::Ngon,
                        [0.0; 3],
                        [0.0; 3],
                        [1.0; 3],
                    )
                },
            ),
            (
                "cylinder vertices",
                "vertices",
                3,
                MESH_ADD_VERTS_MAX,
                |value| {
                    validate_cylinder(
                        value,
                        1.0,
                        2.0,
                        PrimitiveFill::Ngon,
                        [0.0; 3],
                        [0.0; 3],
                        [1.0; 3],
                    )
                },
            ),
            (
                "grid x subdivisions",
                "x_subdivisions",
                1,
                // The vertex budget, not the per-axis bound, limits a grid with one row of cells.
                GRID_VERTICES_MAX / 2 - 1,
                |value| validate_grid(value, 1, 2.0, [0.0; 3], [0.0; 3], [1.0; 3]),
            ),
            (
                "grid y subdivisions",
                "y_subdivisions",
                1,
                // The vertex budget, not the per-axis bound, limits a grid with one row of cells.
                GRID_VERTICES_MAX / 2 - 1,
                |value| validate_grid(1, value, 2.0, [0.0; 3], [0.0; 3], [1.0; 3]),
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
                        TorusRadii::MajorMinor {
                            major_radius: 1.0,
                            minor_radius: 0.25,
                        },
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
                        TorusRadii::MajorMinor {
                            major_radius: 1.0,
                            minor_radius: 0.25,
                        },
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
                validate_circle(
                    8,
                    value,
                    PrimitiveFill::Nothing,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
            }),
            ("cone radius1", "radius1", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cone(
                    8,
                    value,
                    0.5,
                    2.0,
                    PrimitiveFill::Ngon,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
            }),
            ("cone radius2", "radius2", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cone(
                    8,
                    1.0,
                    value,
                    2.0,
                    PrimitiveFill::Ngon,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
            }),
            ("cone depth", "depth", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cone(
                    8,
                    1.0,
                    0.5,
                    value,
                    PrimitiveFill::Ngon,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
            }),
            ("cube size", "size", OBJECT_ADD_SIZE_MAX, |value| {
                validate_size("primitive_cube_add", value, [0.0; 3], [0.0; 3], [1.0; 3])
            }),
            ("cylinder radius", "radius", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cylinder(
                    8,
                    value,
                    2.0,
                    PrimitiveFill::Ngon,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
            }),
            ("cylinder depth", "depth", OBJECT_ADD_SIZE_MAX, |value| {
                validate_cylinder(
                    8,
                    1.0,
                    value,
                    PrimitiveFill::Ngon,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )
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
                        TorusRadii::MajorMinor {
                            major_radius: value,
                            minor_radius: 0.25,
                        },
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
                        TorusRadii::MajorMinor {
                            major_radius: 1.0,
                            minor_radius: value,
                        },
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
                        TorusRadii::ExteriorInterior {
                            exterior_radius: value,
                            interior_radius: 0.0,
                        },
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
                        TorusRadii::ExteriorInterior {
                            exterior_radius: TORUS_RADIUS_MAX,
                            interior_radius: value,
                        },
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
                    validate_circle(8, 1.0, PrimitiveFill::Nothing, location, rotation, scale)
                },
            ),
            (
                "cone transforms",
                OBJECT_ADD_SIZE_MAX,
                true,
                |location, rotation, scale| {
                    validate_cone(
                        8,
                        1.0,
                        0.5,
                        2.0,
                        PrimitiveFill::Ngon,
                        location,
                        rotation,
                        scale,
                    )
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
                    validate_cylinder(8, 1.0, 2.0, PrimitiveFill::Ngon, location, rotation, scale)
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
                        TorusRadii::MajorMinor {
                            major_radius: 1.0,
                            minor_radius: 0.25,
                        },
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
    fn torus_ext_int_requires_outer_radius_not_below_inner_radius() {
        assert!(
            validate_torus(
                8,
                6,
                TorusRadii::ExteriorInterior {
                    exterior_radius: 1.25,
                    interior_radius: 1.25
                },
                [0.0; 3],
                [0.0; 3]
            )
            .is_ok(),
            "exterior-interior torus radii may be equal"
        );
        assert!(
            validate_torus(
                8,
                6,
                TorusRadii::MajorMinor {
                    major_radius: 0.75,
                    minor_radius: 1.25
                },
                [0.0; 3],
                [0.0; 3]
            )
            .is_ok(),
            "major-minor torus radii may exceed the major radius"
        );
        assert!(
            matches!(
                validate_torus(8, 6, TorusRadii::ExteriorInterior { exterior_radius: 0.75, interior_radius: 1.25 }, [0.0; 3], [0.0; 3]),
                Err(BlError::ValueError(message))
                    if message.contains("abso_major_rad") && message.contains("EXT_INT")
            ),
            "exterior-interior radii with outer below inner must be rejected"
        );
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
                assert!(
                    matches!(
                        *primary,
                        BlError::PartialMutation {
                            operation: EDIT_PRIMITIVE_OPERATION,
                            completed_steps: 1,
                            source,
                    } if matches!(&*source, BlError::ValueError(message) if message == "operator failed")
                    ),
                    "operator failure must remain the primary partial mutation"
                );
                assert!(
                    matches!(
                        *cleanup,
                        BlError::ValueError(message) if message == "mode exit failed"
                    ),
                    "mode exit failure must remain the cleanup error"
                );
            }
            other => panic!("expected partial primary and cleanup errors, got {other:?}"),
        }

        assert!(
            matches!(
                finish_primitive_edit_mode::<()>(
                    Ok(()),
                    Err(BlError::ValueError("mode exit failed".to_owned()))
                ),
                Err(BlError::PartialMutation {
                    operation: EDIT_PRIMITIVE_OPERATION,
                    completed_steps: 1,
                    source,
                }) if matches!(&*source, BlError::ValueError(message) if message == "mode exit failed")
            ),
            "mode exit failure after operator success must be partial mutation"
        );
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
        assert!(
            matches!(
                error,
                BlError::ValueError(message) if message == "no parent"
            ),
            "proven preflight failure must be returned unchanged"
        );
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
                assert!(
                    matches!(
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
                    ),
                    "partial edit entry and cleanup errors must both be preserved"
                );
                assert!(
                    matches!(
                        cleanup.as_ref(),
                        BlError::ValueError(message) if message == "Object cleanup raised"
                    ),
                    "object cleanup failure must remain the cleanup error"
                );
            }
            other => panic!("expected entry and cleanup diagnostics, got {other:?}"),
        }
    }
}
