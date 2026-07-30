//! Shared raw-pyo3 idioms used across the hand type layer, kept in one place so the
//! `Ext` modules don't each re-implement them.
use pyo3::{intern, prelude::*, types::PyDict, Bound};

use crate::result::Result;

/// Runs a guarded operation whose cleanup must always execute: returns the `primary`
/// error if it failed (so a cleanup error never masks it), otherwise propagates the
/// `cleanup` result. The caller runs the primary body and the cleanup unconditionally,
/// then combines them here.
pub(crate) fn finish_with_cleanup<T>(primary: Result<T>, cleanup: Result<()>) -> Result<T> {
    match primary {
        Err(e) => Err(e),
        Ok(value) => cleanup.map(|()| value),
    }
}

/// Reads `len` floats from `collection.foreach_get` into an `array.array('f')` out-buffer
/// (a Rust `Vec` passed to `foreach_get` is not filled in place). `attr = Some(name)` uses
/// the two-argument form for a collection of structs (e.g. mesh `vertices`,
/// `foreach_get("co", buf)`); `attr = None` uses the single-argument form for a flat
/// property array (e.g. `image.pixels`, `foreach_get(buf)`).
pub(crate) fn foreach_get_f32<'py>(
    collection: &Bound<'py, PyAny>,
    py: Python<'py>,
    attr: Option<&str>,
    len: usize,
) -> Result<Vec<f32>> {
    let buf = py
        .import(intern!(py, "array"))?
        .call_method1(intern!(py, "array"), ("f", vec![0.0f32; len]))?;
    match attr {
        Some(name) => {
            collection.call_method1(intern!(py, "foreach_get"), (name, &buf))?;
        }
        None => {
            collection.call_method1(intern!(py, "foreach_get"), (&buf,))?;
        }
    }
    Ok(buf.extract::<Vec<f32>>()?)
}

/// `collection.get(key)` → `Some(extract::<T>())`, or `None` when the key is absent
/// (the value is Python `None`). Works for both bpy prop-collections and id-property
/// mappings.
pub(crate) fn get_opt<'py, T>(
    collection: &Bound<'py, PyAny>,
    py: Python<'py>,
    key: &str,
) -> Result<Option<T>>
where
    T: for<'a> FromPyObject<'a, 'py>,
{
    let value = collection.call_method1(intern!(py, "get"), (key,))?;
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(value.extract::<T>().map_err(Into::<PyErr>::into)?))
    }
}

/// Flattens `rows` of `K`-element f32 arrays into one row-major `Vec<f32>`, for feeding
/// `foreach_set`.
pub(crate) fn flatten<const K: usize>(rows: &[[f32; K]]) -> Vec<f32> {
    rows.iter().flatten().copied().collect()
}

/// A `bpy.context.temp_override` kwargs dict targeting a single object as the active +
/// sole selected object — the context most object-scoped `bpy.ops` operators read.
pub(crate) fn single_object_override<'py>(
    py: Python<'py>,
    object: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyDict>> {
    let overrides = PyDict::new(py);
    overrides.set_item(intern!(py, "object"), object)?;
    overrides.set_item(intern!(py, "active_object"), object)?;
    overrides.set_item(intern!(py, "selected_objects"), vec![object])?;
    Ok(overrides)
}

/// The active scene's master collection (`bpy.context.scene.collection`).
pub(crate) fn scene_master_collection(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?
        .getattr(intern!(py, "collection"))?)
}

#[cfg(test)]
mod tests {
    use super::flatten;

    #[test]
    fn flatten_is_row_major() {
        assert_eq!(
            flatten(&[[1.0f32, 2.0, 3.0], [4.0, 5.0, 6.0]]),
            vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
        );
        assert_eq!(flatten::<2>(&[]), Vec::<f32>::new());
    }
}
