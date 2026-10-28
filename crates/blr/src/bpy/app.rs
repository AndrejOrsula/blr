//! Bindings for [`bpy.app`](https://docs.blender.org/api/latest/bpy.app.html).
use crate::foundation::result::Result;
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::PyAnyMethods;
use std::path::Path;
use std::path::PathBuf;

/// Borrows the `bpy.app` module.
fn app(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py.import(intern!(py, "bpy"))?.getattr(intern!(py, "app"))?)
}

/// `bpy.app.binary_path` — absolute path to the Blender executable.
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not a path.
pub fn binary_path(py: Python<'_>) -> Result<PathBuf> {
    Ok(app(py)?.getattr(intern!(py, "binary_path"))?.extract()?)
}

/// Sets `bpy.app.binary_path` to `path`.
///
/// # Errors
///
/// Returns [`BlError::ValueError`](crate::BlError::ValueError) if `path` is not valid UTF-8,
/// checked before Python is touched, and [`BlError::PyError`](crate::BlError::PyError) if `bpy`
/// cannot be imported or Blender rejects the assignment.
pub fn set_binary_path(py: Python<'_>, path: &Path) -> Result<()> {
    let path = crate::bpy::filepath_arg(path)?;
    app(py)?.setattr(intern!(py, "binary_path"), path)?;
    Ok(())
}

/// `bpy.app.tempdir` — temporary directory in use for this session.
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not a path.
pub fn tempdir(py: Python<'_>) -> Result<PathBuf> {
    Ok(app(py)?.getattr(intern!(py, "tempdir"))?.extract()?)
}

/// `bpy.app.background` — `true` when Blender runs without a GUI (background mode).
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not a `bool`.
pub fn background(py: Python<'_>) -> Result<bool> {
    Ok(app(py)?.getattr(intern!(py, "background"))?.extract()?)
}

/// `bpy.app.factory_startup` — `true` when Blender started with `--factory-startup`.
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not a `bool`.
pub fn factory_startup(py: Python<'_>) -> Result<bool> {
    Ok(app(py)?
        .getattr(intern!(py, "factory_startup"))?
        .extract()?)
}

/// `bpy.app.version_cycle` — build status string, e.g. `"release"`, `"alpha"`, or `"beta"`.
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not a string.
pub fn version_cycle(py: Python<'_>) -> Result<String> {
    Ok(app(py)?.getattr(intern!(py, "version_cycle"))?.extract()?)
}

/// `bpy.app.version_string` — version as a human-readable string, e.g. `"5.2.2 LTS"`.
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not a string.
pub fn version_string(py: Python<'_>) -> Result<String> {
    Ok(app(py)?.getattr(intern!(py, "version_string"))?.extract()?)
}

/// `bpy.app.version` — Blender version as `[major, minor, patch]`.
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not three integers that each fit in a `u8`.
pub fn version(py: Python<'_>) -> Result<[u8; 3]> {
    Ok(app(py)?.getattr(intern!(py, "version"))?.extract()?)
}

/// `bpy.app.version_file` — version of the `.blend` file currently loaded, as `[major, minor, patch]`.
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported, the
/// attribute cannot be read, or its value is not three integers that each fit in a `u8`.
pub fn version_file(py: Python<'_>) -> Result<[u8; 3]> {
    Ok(app(py)?.getattr(intern!(py, "version_file"))?.extract()?)
}

/// `bpy.app.build_options` — raw `bpy.app.build_options` module (compile-time feature flags).
///
/// # Errors
///
/// Returns [`BlError::PyError`](crate::BlError::PyError) if `bpy` cannot be imported or the
/// attribute cannot be read.
pub fn build_options(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(app(py)?.getattr(intern!(py, "build_options"))?)
}
