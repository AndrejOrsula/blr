//! Attribute-authoring ergonomics for the generated [`Mesh`] newtype.
//!
//! Blender meshes carry *named attributes* — per-vertex/-edge/-face/-corner data (floats,
//! integers, booleans, vectors, colors, UVs) that geometry-nodes and shaders read by name.
//! [`MeshAttributeExt`] lets callers create those attributes and bulk-write their values from
//! Rust slices, the authoring counterpart to the read access the generated
//! [`MeshMethods`] accessors already provide.
//!
//! Creation goes through `mesh.attributes.new` / `mesh.color_attributes.new` / `mesh.uv_layers.new`
//! and values are written with `foreach_set` — a non-RNA Python method — so the whole module uses
//! raw pyo3 on the bound mesh (the idiom in [`crate::CollectionExt`]).
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{Attribute_data_type, Attribute_domain, Mesh, Object};
//!
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let _cube = Object::new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             true,
//!             [0.0; 3],
//!             [0.0; 3],
//!             [1.0; 3],
//!         )?;
//!         let mesh = Mesh::from_active(access)?;
//!         // Author a UV map and a per-corner color, then a generic per-face integer attribute.
//!         let n_loops = 24usize; // default cube: 6 quad faces x 4 corners
//!         mesh.set_uv_map(access, "UVMap", &vec![[0.0, 0.0]; n_loops])?;
//!         mesh.set_color_attribute(
//!             access,
//!             "Col",
//!             Attribute_domain::Corner,
//!             &vec![[1.0, 0.0, 0.0, 1.0]; n_loops],
//!         )?;
//!         let _ids = mesh.add_attribute(
//!             access,
//!             "face_id",
//!             Attribute_data_type::Int,
//!             Attribute_domain::Face,
//!         )?;
//!         mesh.remove_attribute(access, "face_id")?;
//!         Ok(())
//!     })
//!     .unwrap();
//! ```
use blr_sys::bpy::types::{Attribute, Attribute_data_type, Attribute_domain, Mesh, MeshMethods};
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*, types::PyDict};

use crate::runtime::SessionAccess;
use crate::utils::pyx::flatten;
use crate::{error::BlError, result::Result};

/// Number of elements in `domain` for this mesh (`mesh.attributes.domain_size(domain)`), e.g.
/// vertices for `POINT`, loops for `CORNER`.
fn domain_size(mesh: &Mesh, py: Python, domain: Attribute_domain) -> Result<usize> {
    let size: i64 = mesh
        .bind(py)
        .getattr(intern!(py, "attributes"))?
        .call_method1(intern!(py, "domain_size"), (domain.as_py_name(),))?
        .extract()?;
    usize::try_from(size).map_err(|_| {
        BlError::ValueError(format!(
            "mesh attribute domain size for {} does not fit in usize: {size}",
            domain.as_py_name()
        ))
    })
}

/// Validates that `rows` (one value per domain element) equals `domain_size(domain)` before any
/// attribute is created or written, so a length mismatch leaves the mesh untouched. Returns
/// [`BlError::ValueError`] naming the expected vs. actual element and value counts (`components`
/// values per element). Call this *first* in every setter.
fn ensure_domain_len(
    mesh: &Mesh,
    py: Python,
    domain: Attribute_domain,
    rows: usize,
    components: usize,
) -> Result<()> {
    let n_elems = domain_size(mesh, py, domain)?;
    let expected_values = n_elems.checked_mul(components).ok_or_else(|| {
        BlError::ValueError(format!(
            "{} domain value count overflows usize",
            domain.as_py_name()
        ))
    })?;
    let actual_values = rows.checked_mul(components).ok_or_else(|| {
        BlError::ValueError(format!(
            "provided {} value count overflows usize",
            domain.as_py_name()
        ))
    })?;
    if rows != n_elems {
        return Err(BlError::ValueError(format!(
            "expected {n_elems} {} element(s) ({} value(s)), got {rows} ({} value(s))",
            domain.as_py_name(),
            expected_values,
            actual_values
        )));
    }
    Ok(())
}

/// Gets the attribute named `name` from `mesh.<group_attr>` if it exists (validating that its
/// `data_type`/`domain` match `data_type`/`domain`), otherwise creates it there. `group_attr` is
/// `"attributes"` or `"color_attributes"`. Returns [`BlError::ValueError`] when an existing
/// attribute of that name has a different type or domain (never clobbers).
fn upsert_in_group(
    mesh: &Mesh,
    py: Python,
    group_attr: &str,
    name: &str,
    data_type: Attribute_data_type,
    domain: Attribute_domain,
) -> Result<Attribute> {
    let group = mesh.bind(py).getattr(group_attr)?;
    let existing = group.call_method1(intern!(py, "get"), (name,))?;
    if existing.is_none() {
        Ok(group
            .call_method1(
                intern!(py, "new"),
                (name, data_type.as_py_name(), domain.as_py_name()),
            )?
            .extract()?)
    } else {
        let got_type: String = existing.getattr(intern!(py, "data_type"))?.extract()?;
        let got_domain: String = existing.getattr(intern!(py, "domain"))?.extract()?;
        if got_type != data_type.as_py_name() || got_domain != domain.as_py_name() {
            return Err(BlError::ValueError(format!(
                "attribute {name:?} already exists as {got_type}/{got_domain}; \
                 cannot reuse it as {}/{}",
                data_type.as_py_name(),
                domain.as_py_name()
            )));
        }
        Ok(existing.extract()?)
    }
}

/// Writes `flat` into `attr.data` via the non-RNA `foreach_set(elem, flat)` Python method.
fn write_foreach<'py, V>(attr: &Attribute, py: Python<'py>, elem: &str, flat: V) -> Result<()>
where
    V: IntoPyObject<'py>,
{
    attr.bind(py)
        .getattr(intern!(py, "data"))?
        .call_method1(intern!(py, "foreach_set"), (elem, flat))?;
    Ok(())
}

/// Attribute-authoring ergonomics for the generated [`Mesh`] newtype.
pub trait MeshAttributeExt: Sized {
    /// Adds an empty named attribute (default values) of `data_type` on `domain`
    /// (`mesh.attributes.new(name, type, domain)`), returning it.
    fn add_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        data_type: Attribute_data_type,
        domain: Attribute_domain,
    ) -> Result<Attribute>;

    /// Removes the attribute named `name`. Returns `Ok(true)` if one was removed, `Ok(false)`
    /// if none existed (idempotent).
    fn remove_attribute(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<bool>;

    /// Upserts a `FLOAT` attribute on `domain` and writes `values` (one float per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created).
    fn set_float_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[f32],
    ) -> Result<Attribute>;

    /// Upserts an `INT` attribute on `domain` and writes `values` (one int per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created).
    fn set_int_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[i32],
    ) -> Result<Attribute>;

    /// Upserts a `BOOLEAN` attribute on `domain` and writes `values` (one bool per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created).
    fn set_bool_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[bool],
    ) -> Result<Attribute>;

    /// Upserts a `FLOAT_VECTOR` attribute on `domain` and writes `values` (3 floats per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created).
    fn set_vector_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 3]],
    ) -> Result<Attribute>;

    /// Upserts a `FLOAT_COLOR` color attribute on `domain` (`POINT` or `CORNER`) via
    /// `mesh.color_attributes`, sets it as the active color, and writes `values` (RGBA, 4 floats
    /// per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created and the active color is not moved).
    fn set_color_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 4]],
    ) -> Result<Attribute>;

    /// Upserts a UV map named `name` via `mesh.uv_layers.new`, sets it as the active render UV,
    /// and writes `uvs` (one UV per mesh loop / `CORNER` element).
    ///
    /// A length that does not match the loop count returns [`BlError::ValueError`] and leaves the
    /// mesh unchanged (no UV map is created and the active render UV is not moved).
    fn set_uv_map(&self, access: SessionAccess<'_, '_>, name: &str, uvs: &[[f32; 2]])
        -> Result<()>;
}

impl MeshAttributeExt for Mesh {
    fn add_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        data_type: Attribute_data_type,
        domain: Attribute_domain,
    ) -> Result<Attribute> {
        let py = access.raw_python();
        Ok(self
            .bind(py)
            .getattr(intern!(py, "attributes"))?
            .call_method1(
                intern!(py, "new"),
                (name, data_type.as_py_name(), domain.as_py_name()),
            )?
            .extract()?)
    }

    fn remove_attribute(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<bool> {
        let py = access.raw_python();
        let group = self.attributes(py)?;
        match group.get_by_key(py, name)? {
            None => Ok(false),
            Some(existing) => {
                group
                    .bind(py)
                    .call_method1(intern!(py, "remove"), (existing.bind(py),))?;
                Ok(true)
            }
        }
    }

    fn set_float_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[f32],
    ) -> Result<Attribute> {
        let py = access.raw_python();
        ensure_domain_len(self, py, domain, values.len(), 1)?;
        let attr = upsert_in_group(
            self,
            py,
            "attributes",
            name,
            Attribute_data_type::Float,
            domain,
        )?;
        write_foreach(&attr, py, "value", values.to_vec())?;
        Ok(attr)
    }

    fn set_int_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[i32],
    ) -> Result<Attribute> {
        let py = access.raw_python();
        ensure_domain_len(self, py, domain, values.len(), 1)?;
        let attr = upsert_in_group(
            self,
            py,
            "attributes",
            name,
            Attribute_data_type::Int,
            domain,
        )?;
        write_foreach(&attr, py, "value", values.to_vec())?;
        Ok(attr)
    }

    fn set_bool_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[bool],
    ) -> Result<Attribute> {
        let py = access.raw_python();
        ensure_domain_len(self, py, domain, values.len(), 1)?;
        let attr = upsert_in_group(
            self,
            py,
            "attributes",
            name,
            Attribute_data_type::Boolean,
            domain,
        )?;
        write_foreach(&attr, py, "value", values.to_vec())?;
        Ok(attr)
    }

    fn set_vector_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 3]],
    ) -> Result<Attribute> {
        let py = access.raw_python();
        ensure_domain_len(self, py, domain, values.len(), 3)?;
        let attr = upsert_in_group(
            self,
            py,
            "attributes",
            name,
            Attribute_data_type::FloatVector,
            domain,
        )?;
        write_foreach(&attr, py, "vector", flatten(values))?;
        Ok(attr)
    }

    fn set_color_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 4]],
    ) -> Result<Attribute> {
        let py = access.raw_python();
        ensure_domain_len(self, py, domain, values.len(), 4)?;
        let attr = upsert_in_group(
            self,
            py,
            "color_attributes",
            name,
            Attribute_data_type::FloatColor,
            domain,
        )?;
        // Make it the active color (deterministic on both the create and reuse paths).
        self.bind(py)
            .getattr(intern!(py, "color_attributes"))?
            .setattr(intern!(py, "active_color"), attr.bind(py))?;
        write_foreach(&attr, py, "color", flatten(values))?;
        Ok(attr)
    }

    fn set_uv_map(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        uvs: &[[f32; 2]],
    ) -> Result<()> {
        let py = access.raw_python();
        ensure_domain_len(self, py, Attribute_domain::Corner, uvs.len(), 2)?;
        let uv_layers = self.bind(py).getattr(intern!(py, "uv_layers"))?;
        let existing = uv_layers.call_method1(intern!(py, "get"), (name,))?;
        let layer = if existing.is_none() {
            // Bypass positional `new`: Blender 5.2 made `name` keyword-only
            // (`UVLoopLayers.new(name="UVMap", do_init=True)`), so the positional call raises
            // `TypeError`.
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "name"), name)?;
            uv_layers.call_method(intern!(py, "new"), (), Some(&kwargs))?
        } else {
            existing
        };
        // Make it the active render UV (deterministic on both the create and reuse paths).
        layer.setattr(intern!(py, "active_render"), true)?;
        layer
            .getattr(intern!(py, "data"))?
            .call_method1(intern!(py, "foreach_set"), ("uv", flatten(uvs)))?;
        Ok(())
    }
}
