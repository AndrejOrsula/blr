//! Ergonomics for the generated [`Mesh`] newtype.
//!
//! Property/method accessors come from the generated `MeshMethods`/`IDMethods` traits; only the
//! workflow ergonomics survive here. `from_pydata` is a non-RNA Python convenience method (absent
//! from `MeshMethods`), so it is reached via `getattr` + call.
use crate::{bpy, error::BlError, result::Result, types::objects::object::ObjectExt};
use blr_sys::bpy::types::{
    BlendDataMethods, IDMethods, Mesh, Object, ObjectMethods, Object_mode, Object_type,
};
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*};

// Re-exported so callers get the generated RNA accessors (vertices, polygons, ...) in scope.
pub use blr_sys::bpy::types::MeshMethods;

/// Ergonomic extension methods for the generated [`Mesh`] newtype.
pub trait MeshExt: Sized {
    /// Looks up an existing mesh data-block by name.
    fn from_name(py: Python, name: &str) -> Result<Mesh>;
    /// Returns the mesh data-block of the active object.
    fn from_active(py: Python) -> Result<Mesh>;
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
    /// Returns every mesh-type object that uses this mesh as its data block.
    fn parent_objects(&self, py: Python) -> Result<Vec<Object>>;
    /// Returns the first mesh-type object that uses this mesh as its data block, if any.
    fn find_parent_object(&self, py: Python) -> Result<Option<Object>>;
    /// Activates the parent object and switches it to edit mode.
    fn set_edit_mode(&self, py: Python) -> Result<()>;
}

impl MeshExt for Mesh {
    fn from_name(py: Python, name: &str) -> Result<Mesh> {
        bpy::data(py)?
            .meshes(py)?
            .get_by_key(py, name)?
            .ok_or_else(|| BlError::ValueError(format!("There is no mesh named '{name}'")))
    }

    fn from_active(py: Python) -> Result<Mesh> {
        let object = <Object as ObjectExt>::try_from_active(py)?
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
            // `validate` returns true when it found and *repaired* invalid geometry (degenerate or
            // duplicate faces, out-of-range indices, …). This constructor rejects malformed input;
            // free the data-block we just created via `from_pydata` (best-effort dynamic
            // `bpy.data.meshes.remove`) rather than orphaning it in `bpy.data.meshes`, and report
            // accurately (the geometry was repairable, not unusable).
            let _ = py
                .import(intern!(py, "bpy"))
                .and_then(|b| b.getattr(intern!(py, "data")))
                .and_then(|d| d.getattr(intern!(py, "meshes")))
                .and_then(|m| m.call_method1(intern!(py, "remove"), (&bound,)));
            return Err(BlError::ValueError(format!(
                "Mesh '{name}' contained invalid geometry that Blender had to repair; the input \
                 was malformed and has been discarded"
            )));
        }
        Ok(self)
    }

    fn parent_objects(&self, py: Python) -> Result<Vec<Object>> {
        let self_bound = self.bind(py);
        let mut parents = Vec::new();
        for object in bpy::data(py)?.objects(py)?.iter(py)? {
            if matches!(object.r#type(py)?, Object_type::Mesh)
                && object
                    .bind(py)
                    .getattr(intern!(py, "data"))
                    .map(|data| data.is(self_bound))
                    .unwrap_or(false)
            {
                parents.push(object);
            }
        }
        Ok(parents)
    }

    fn find_parent_object(&self, py: Python) -> Result<Option<Object>> {
        let self_bound = self.bind(py);
        for object in bpy::data(py)?.objects(py)?.iter(py)? {
            if matches!(object.r#type(py)?, Object_type::Mesh)
                && object
                    .bind(py)
                    .getattr(intern!(py, "data"))
                    .map(|data| data.is(self_bound))
                    .unwrap_or(false)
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
