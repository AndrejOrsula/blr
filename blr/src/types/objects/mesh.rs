//! Ergonomics for the generated [`Mesh`] newtype.
//!
//! Property/method accessors come from the generated `MeshMethods`/`IDMethods` traits; only the
//! workflow ergonomics survive here. `from_pydata` is a non-RNA Python convenience method (absent
//! from `MeshMethods`), so it is reached via `getattr` + call.
use crate::{bpy, error::BlError, result::Result, types::objects::object::ObjectExt};
use blr_sys::bpy::types::{
    BlendDataMethods, IDMethods, Mesh, Object, ObjectMethods, Object_mode, Object_type,
};
use pyo3::{intern, prelude::*};

// Re-exported so callers get the generated RNA accessors (vertices, polygons, ...) in scope.
pub use blr_sys::bpy::types::MeshMethods;

/// Ergonomic extension methods for the generated [`Mesh`] newtype.
pub trait MeshExt: Sized {
    /// Looks up an existing mesh data-block by name.
    fn try_from_name(py: Python, name: &str) -> Result<Mesh>;
    /// Returns the mesh data-block of the active object.
    fn try_from_active(py: Python) -> Result<Mesh>;
    /// Fills this mesh from raw vertex/edge/face data and validates it.
    ///
    /// Consumes and returns `self`; mirrors bpy's `Mesh.from_pydata`, hence the `from_`
    /// prefix on a method that takes `self`.
    #[allow(clippy::wrong_self_convention)]
    fn from_data(
        self,
        py: Python,
        name: &str,
        vertices: Vec<[f64; 3]>,
        edges: Vec<[usize; 2]>,
        faces: Vec<Vec<usize>>,
    ) -> Result<Mesh>;
    /// Returns every mesh-type object whose name the mesh's full name contains.
    fn get_parent_objects(&self, py: Python) -> Result<Vec<Object>>;
    /// Returns the first parent object (mesh shares the object's name), if any.
    fn find_parent_object(&self, py: Python) -> Result<Option<Object>>;
    /// Activates the parent object and switches it to edit mode.
    fn set_edit_mode(&self, py: Python) -> Result<()>;
}

impl MeshExt for Mesh {
    fn try_from_name(py: Python, name: &str) -> Result<Mesh> {
        bpy::data(py)?
            .meshes(py)?
            .get_by_key(py, name)?
            .ok_or_else(|| BlError::ValueError(format!("There is no mesh named '{name}'")))
    }

    fn try_from_active(py: Python) -> Result<Mesh> {
        let object = <Object as ObjectExt>::from_active(py)?
            .ok_or_else(|| BlError::ValueError("There is no active object".to_string()))?;
        Ok(object
            .bind(py)
            .getattr(intern!(py, "data"))?
            .extract::<Mesh>()?)
    }

    fn from_data(
        self,
        py: Python,
        name: &str,
        vertices: Vec<[f64; 3]>,
        edges: Vec<[usize; 2]>,
        faces: Vec<Vec<usize>>,
    ) -> Result<Mesh> {
        let bound = self.bind(py);
        // `from_pydata` is a non-RNA Python convenience method, hence the dynamic call.
        bound.call_method1(intern!(py, "from_pydata"), (vertices, edges, faces))?;
        let had_invalid_geometry: bool = bound
            .call_method1(intern!(py, "validate"), (false, true))?
            .extract()?;
        if had_invalid_geometry {
            Err(BlError::ValueError(format!(
                "Mesh '{name}' contained invalid geometry that could not be used"
            )))
        } else {
            Ok(self)
        }
    }

    fn get_parent_objects(&self, py: Python) -> Result<Vec<Object>> {
        let mesh_name = self.name_full(py)?;
        let mut parents = Vec::new();
        for object in bpy::data(py)?.objects(py)?.iter(py)? {
            if matches!(object.r#type(py)?, Object_type::Mesh)
                && mesh_name.contains(&object.name_full(py)?)
            {
                parents.push(object);
            }
        }
        Ok(parents)
    }

    fn find_parent_object(&self, py: Python) -> Result<Option<Object>> {
        let mesh_name = self.name_full(py)?;
        for object in bpy::data(py)?.objects(py)?.iter(py)? {
            if matches!(object.r#type(py)?, Object_type::Mesh)
                && mesh_name.contains(&object.name_full(py)?)
            {
                return Ok(Some(object));
            }
        }
        Ok(None)
    }

    fn set_edit_mode(&self, py: Python) -> Result<()> {
        match self.find_parent_object(py)? {
            None => Err(BlError::ValueError(format!(
                "Mesh '{}' has no parent object",
                self.name(py)?
            ))),
            Some(object) => {
                object.set_active(py)?;
                object.set_mode(py, Object_mode::Edit)
            }
        }
    }
}
