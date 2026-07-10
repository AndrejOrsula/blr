//! Mesh primitive constructors (ergonomics over `bpy.ops.mesh.primitive_*_add`).
#![allow(clippy::too_many_arguments)]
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
    ($py:ident { $($key:literal : $value:expr),* $(,)? }) => {{
        let dict = PyDict::new($py);
        $( dict.set_item(intern!($py, $key), $value)?; )*
        dict
    }};
}

fn active_object_required(py: Python) -> Result<Object> {
    <Object as ObjectExt>::try_from_active(py)?
        .ok_or_else(|| BlError::ValueError("There is no active object".to_string()))
}

/// Constructs new objects from mesh primitives (each leaves the new object active).
pub trait ObjectPrimitivesExt: Sized {
    /// Creates a new circle mesh object (`mesh.primitive_circle_add`).
    fn new_mesh_primitive_circle(
        py: Python,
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
        py: Python,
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
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new cylinder mesh object (`mesh.primitive_cylinder_add`).
    fn new_mesh_primitive_cylinder(
        py: Python,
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
        py: Python,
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
        py: Python,
        subdivisions: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new Suzanne (monkey) mesh object (`mesh.primitive_monkey_add`).
    fn new_mesh_primitive_monkey(
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new plane mesh object (`mesh.primitive_plane_add`).
    fn new_mesh_primitive_plane(
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object>;
    /// Creates a new torus mesh object (`mesh.primitive_torus_add`).
    fn new_mesh_primitive_torus(
        py: Python,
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
        py: Python,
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
        py: Python,
        vertices: u32,
        radius: f64,
        fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "fill_type": fill_type,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_circle_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_cone(
        py: Python,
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
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius1": radius1, "radius2": radius2, "depth": depth,
            "end_fill_type": end_fill_type, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_cone_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_cube(
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_cube_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_cylinder(
        py: Python,
        vertices: u32,
        radius: f64,
        depth: f64,
        end_fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "depth": depth, "end_fill_type": end_fill_type,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_cylinder_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_grid(
        py: Python,
        x_subdivisions: u32,
        y_subdivisions: u32,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "x_subdivisions": x_subdivisions, "y_subdivisions": y_subdivisions, "size": size,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_grid_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_ico_sphere(
        py: Python,
        subdivisions: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "subdivisions": subdivisions, "radius": radius, "calc_uvs": calc_uvs,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_ico_sphere_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_monkey(
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_monkey_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_plane(
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_plane_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_torus(
        py: Python,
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
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "align": Alignment::World, "location": location, "rotation": rotation,
            "major_segments": major_segments, "minor_segments": minor_segments, "mode": mode,
            "major_radius": major_radius, "minor_radius": minor_radius,
            "abso_major_rad": abso_major_rad, "abso_minor_rad": abso_minor_rad,
            "generate_uvs": generate_uvs,
        });
        bpy::ops_call(py, "mesh", "primitive_torus_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh_primitive_uv_sphere(
        py: Python,
        segments: u32,
        ring_count: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = kw!(py {
            "segments": segments, "ring_count": ring_count, "radius": radius, "calc_uvs": calc_uvs,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        bpy::ops_call(py, "mesh", "primitive_uv_sphere_add", &kwargs)?;
        active_object_required(py)
    }
}

/// Adds mesh primitives to an existing mesh (entering the parent object's edit mode first).
pub trait MeshPrimitivesExt: Sized {
    /// Adds a circle primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_circle(
        &self,
        py: Python,
        vertices: u32,
        radius: f64,
        fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a cube primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_cube(
        &self,
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()>;
    /// Adds a UV sphere primitive to this mesh, entering the parent object's edit mode first.
    fn add_primitive_uv_sphere(
        &self,
        py: Python,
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
        py: Python,
        vertices: u32,
        radius: f64,
        fill_type: &str,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        // Resolve the parent object before entering edit mode so we can exit it unconditionally.
        let parent = self.find_parent_object(py)?.ok_or_else(|| {
            BlError::ValueError(format!(
                "Mesh '{}' has no parent object",
                self.name(py).unwrap_or_default()
            ))
        })?;
        self.set_edit_mode(py)?;
        let kwargs = kw!(py {
            "vertices": vertices, "radius": radius, "fill_type": fill_type,
            "calc_uvs": calc_uvs, "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        let result: Result<()> = bpy::ops_call(py, "mesh", "primitive_circle_add", &kwargs)
            .map(|_| ())
            .map_err(Into::into);
        // Always return to Object mode (commits bmesh edits); the op error outranks an exit error.
        let exited = ObjectExt::set_mode(&parent, py, Object_mode::Object);
        finish_with_cleanup(result, exited)
    }

    fn add_primitive_cube(
        &self,
        py: Python,
        size: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        // Resolve the parent object before entering edit mode so we can exit it unconditionally.
        let parent = self.find_parent_object(py)?.ok_or_else(|| {
            BlError::ValueError(format!(
                "Mesh '{}' has no parent object",
                self.name(py).unwrap_or_default()
            ))
        })?;
        self.set_edit_mode(py)?;
        let kwargs = kw!(py {
            "size": size, "calc_uvs": calc_uvs, "enter_editmode": false,
            "align": Alignment::World, "location": location, "rotation": rotation, "scale": scale,
        });
        let result: Result<()> = bpy::ops_call(py, "mesh", "primitive_cube_add", &kwargs)
            .map(|_| ())
            .map_err(Into::into);
        // Always return to Object mode (commits bmesh edits); the op error outranks an exit error.
        let exited = ObjectExt::set_mode(&parent, py, Object_mode::Object);
        finish_with_cleanup(result, exited)
    }

    fn add_primitive_uv_sphere(
        &self,
        py: Python,
        segments: u32,
        ring_count: u32,
        radius: f64,
        calc_uvs: bool,
        location: [f64; 3],
        rotation: [f64; 3],
        scale: [f64; 3],
    ) -> Result<()> {
        // Resolve the parent object before entering edit mode so we can exit it unconditionally.
        let parent = self.find_parent_object(py)?.ok_or_else(|| {
            BlError::ValueError(format!(
                "Mesh '{}' has no parent object",
                self.name(py).unwrap_or_default()
            ))
        })?;
        self.set_edit_mode(py)?;
        let kwargs = kw!(py {
            "segments": segments, "ring_count": ring_count, "radius": radius, "calc_uvs": calc_uvs,
            "enter_editmode": false, "align": Alignment::World,
            "location": location, "rotation": rotation, "scale": scale,
        });
        let result: Result<()> = bpy::ops_call(py, "mesh", "primitive_uv_sphere_add", &kwargs)
            .map(|_| ())
            .map_err(Into::into);
        // Always return to Object mode (commits bmesh edits); the op error outranks an exit error.
        let exited = ObjectExt::set_mode(&parent, py, Object_mode::Object);
        finish_with_cleanup(result, exited)
    }
}
