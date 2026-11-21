//! Custom-property (ID-property) ergonomics shared by every Blender datablock.
//!
//! [`IdExt`] is blanket-implemented for everything implementing the generated
//! [`IDMethods`], so all 64 datablock newtypes (`Object`, `Mesh`, `Material`,
//! `Scene`, `Collection`, `Image`, ...) gain custom-property access without importing
//! from `blr_sys`. Custom properties are Blender's per-datablock key/value metadata
//! (`id["key"] = value`) — the primary channel for attaching semantic labels, instance
//! IDs, physical parameters, and dataset annotations.
//!
//! Values pass through pyo3 unchanged and are validated by Blender. Supported value
//! types are Blender's id-property types: integers, floats, strings, numeric arrays
//! (via slices/`Vec`), and nested property groups (via a dict-like type). Unsupported
//! values error at the bpy layer.
//!
//! # Gotcha: booleans are stored as integers
//!
//! Blender id-properties have no boolean type, so a `bool` set with
//! [`set_custom_property`](IdExt::set_custom_property) reads back as an `i64` (`== 1`
//! for `true`); [`custom_property`](IdExt::custom_property)`::<bool>` on such a key
//! fails to extract. Use `i64` for boolean-valued properties.
//!
//! # Example
//!
//! ```no_run
//! use blr::Object;
//! use blr::prelude::*;
//!
//! fn main() -> blr::BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session.with_python(|access| {
//!         let obj = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
//!         obj.set_custom_property(access, "class_id", 3_i64)?;
//!         let class_id: Option<i64> = obj.custom_property(access, "class_id")?;
//!         assert_eq!(class_id, Some(3));
//!         assert!(obj.has_custom_property(access, "class_id")?);
//!         assert!(obj.remove_custom_property(access, "class_id")?);
//!         Ok(())
//!     })?;
//!     Ok(())
//! }
//! ```
use blr_sys::bpy::types::IDMethods;
use pyo3::types::PyAnyMethods;
use pyo3::{FromPyObject, IntoPyObject, intern};

use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::python_helpers;

/// Custom-property (ID-property) access for any Blender datablock (blanket-implemented
/// over the generated [`IDMethods`]).
pub trait IdExt: IDMethods {
    /// Sets custom property `key` to `value` (`id[key] = value`). pyo3 converts the
    /// value and Blender validates it; unsupported value types error at the bpy layer.
    ///
    /// # Errors
    ///
    /// Returns `BlError::PyError` when pyo3 cannot convert `value`, Blender rejects it as an
    /// id-property value, or the datablock is no longer valid.
    fn set_custom_property<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
        value: V,
    ) -> Result<()> {
        let py = access.checked_python()?;
        // `key` is a runtime string, so it cannot be `intern!`d (that needs a literal);
        // `set_item` converts the `&str` to a `PyString` itself.
        self.__pyo3_obj().bind(py).set_item(key, value)?;
        Ok(())
    }

    /// Returns custom property `key` extracted as `T`, or `None` if the key is absent.
    /// A key that is present but whose stored type is not convertible to `T` errors.
    ///
    /// # Errors
    ///
    /// Returns `BlError::PyError` when the `get` call fails, for example on a removed datablock, or
    /// when the stored value cannot be extracted as `T`.
    fn custom_property<'py, T: for<'a> FromPyObject<'a, 'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
    ) -> Result<Option<T>> {
        let py = access.checked_python()?;
        // bpy's `.get(key)` returns Python `None` when absent (id-properties never store
        // a real `None`), which avoids `KeyError` handling.
        python_helpers::get_optional::<T>(self.__pyo3_obj().bind(py), py, key)
    }

    /// Returns whether custom property `key` is set (`key in id`).
    ///
    /// # Errors
    ///
    /// Returns `BlError::PyError` when the Python membership test fails, for example on a removed
    /// datablock.
    fn has_custom_property(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<bool> {
        let py = access.checked_python()?;
        Ok(self.__pyo3_obj().bind(py).contains(key)?)
    }

    /// Removes custom property `key`; returns `true` if it was present, `false` if it
    /// was already absent. Idempotent — never errors on a missing key.
    ///
    /// # Errors
    ///
    /// Returns `BlError::PyError` when the Python membership test or deletion fails, for example on
    /// a removed datablock.
    fn remove_custom_property(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<bool> {
        let py = access.checked_python()?;
        let bound = self.__pyo3_obj().bind(py);
        if bound.contains(key)? {
            bound.del_item(key)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Returns the datablock's custom-property keys (`id.keys()`). The list is bpy's
    /// verbatim id-property keys; it may include the reserved `"_RNA_UI"` key if UI
    /// metadata was set elsewhere (this crate never writes it).
    ///
    /// `id.keys()` returns an `IDPropertyGroupViewKeys` view (like a dict-keys view): it is
    /// iterable but does not implement the `Sequence` protocol, so it is collected through the
    /// iterator protocol rather than extracted directly (a direct `Vec<String>` extraction
    /// requires `Sequence` and errors with "object is not an instance of 'Sequence'").
    ///
    /// # Errors
    ///
    /// Returns `BlError::PyError` when `id.keys()` or its iteration fails, or when a key cannot be
    /// extracted as a `String`.
    fn custom_property_keys(&self, access: SessionAccess<'_, '_>) -> Result<Vec<String>> {
        let py = access.checked_python()?;
        let keys = self
            .__pyo3_obj()
            .bind(py)
            .call_method0(intern!(py, "keys"))?;
        let mut result = Vec::new();
        for key in keys.try_iter()? {
            result.push(key?.extract::<String>()?);
        }
        Ok(result)
    }
}

impl<T: IDMethods> IdExt for T {}
