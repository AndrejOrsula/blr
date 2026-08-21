//! Ergonomics for the generated [`Mesh`] newtype.
//!
//! Property/method accessors come from the generated `MeshMethods`/`IDMethods` traits; only the
//! workflow ergonomics survive here. `from_pydata` is a non-RNA Python convenience method (absent
//! from `MeshMethods`), so it is reached via `getattr` + call.
use crate::runtime::SessionAccess;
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
    fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Mesh>;
    /// Returns the mesh data-block of the active object.
    fn from_active(access: SessionAccess<'_, '_>) -> Result<Mesh>;
    /// Fills this mesh from raw vertex/edge/face data and validates it.
    ///
    /// Consumes and returns `self`; mirrors bpy's `Mesh.from_pydata`, hence the `from_`
    /// prefix on a method that takes `self`.
    #[allow(clippy::wrong_self_convention)]
    fn from_data(
        self,
        access: SessionAccess<'_, '_>,
        name: &str,
        vertices: Vec<[f64; 3]>,
        edges: Vec<[usize; 2]>,
        faces: Vec<Vec<usize>>,
    ) -> Result<Mesh>;
    /// Returns every mesh-type object that uses this mesh as its data block.
    fn parent_objects(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Object>>;
    /// Returns the first mesh-type object that uses this mesh as its data block, if any.
    fn find_parent_object(&self, access: SessionAccess<'_, '_>) -> Result<Option<Object>>;
    /// Activates the parent object and switches it to edit mode.
    fn set_edit_mode(&self, access: SessionAccess<'_, '_>) -> Result<()>;
}

impl MeshExt for Mesh {
    fn from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Mesh> {
        let py = access.raw_python();
        bpy::data(py)?
            .meshes(py)?
            .get_by_key(py, name)?
            .ok_or_else(|| BlError::ValueError(format!("There is no mesh named '{name}'")))
    }

    fn from_active(access: SessionAccess<'_, '_>) -> Result<Mesh> {
        let py = access.raw_python();
        let object = <Object as ObjectExt>::try_from_active(access)?
            .ok_or_else(|| BlError::ValueError("There is no active object".to_string()))?;
        Ok(object
            .bind(py)
            .getattr(intern!(py, "data"))?
            .extract::<Mesh>()?)
    }

    fn from_data(
        self,
        access: SessionAccess<'_, '_>,
        name: &str,
        vertices: Vec<[f64; 3]>,
        edges: Vec<[usize; 2]>,
        faces: Vec<Vec<usize>>,
    ) -> Result<Mesh> {
        let py = access.raw_python();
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
            let discarded = py
                .import(intern!(py, "bpy"))
                .and_then(|b| b.getattr(intern!(py, "data")))
                .and_then(|d| d.getattr(intern!(py, "meshes")))
                .and_then(|m| m.call_method1(intern!(py, "remove"), (&bound,)));
            return Err(BlError::ValueError(match discarded {
                Ok(_) => format!(
                    "Mesh '{name}' contained invalid geometry that Blender had to repair; the \
                     input was malformed and the data-block has been discarded"
                ),
                // Report what actually happened: the data-block outlived the failed removal and is
                // still reachable through `bpy.data.meshes`.
                Err(error) => format!(
                    "Mesh '{name}' contained invalid geometry that Blender had to repair; the \
                     input was malformed, and the repaired data-block could not be removed from \
                     `bpy.data.meshes`: {error}"
                ),
            }));
        }
        Ok(self)
    }

    fn parent_objects(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Object>> {
        let py = access.raw_python();
        let self_bound = self.bind(py);
        let mut parents = Vec::new();
        for object in bpy::data(py)?.objects(py)?.iter(py)? {
            if matches!(object.r#type(py)?, Object_type::Mesh) {
                let data = object.bind(py).getattr(intern!(py, "data"))?;
                if data.is(self_bound) {
                    parents.push(object);
                }
            }
        }
        Ok(parents)
    }

    fn find_parent_object(&self, access: SessionAccess<'_, '_>) -> Result<Option<Object>> {
        let py = access.raw_python();
        let self_bound = self.bind(py);
        for object in bpy::data(py)?.objects(py)?.iter(py)? {
            if matches!(object.r#type(py)?, Object_type::Mesh) {
                let data = object.bind(py).getattr(intern!(py, "data"))?;
                if data.is(self_bound) {
                    return Ok(Some(object));
                }
            }
        }
        Ok(None)
    }

    fn set_edit_mode(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.raw_python();
        match self.find_parent_object(access)? {
            None => Err(BlError::ValueError(format!(
                "Mesh '{}' has no parent object",
                self.name(py)?
            ))),
            Some(object) => {
                object.set_active(access)?;
                object.set_mode(access, Object_mode::Edit)
            }
        }
    }
}
