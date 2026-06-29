//! Bindings for [`bpy.app`](https://docs.blender.org/api/latest/bpy.app.html).
use crate::result::Result;
use pyo3::{intern, prelude::*};
use std::path::{Path, PathBuf};

/// Borrows the `bpy.app` module.
fn app(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py.import(intern!(py, "bpy"))?.getattr(intern!(py, "app"))?)
}

pub fn binary_path(py: Python) -> Result<PathBuf> {
    Ok(app(py)?.getattr(intern!(py, "binary_path"))?.extract()?)
}

pub fn set_binary_path(py: Python, path: &Path) -> Result<()> {
    app(py)?.setattr(intern!(py, "binary_path"), path)?;
    Ok(())
}

pub fn tempdir(py: Python) -> Result<PathBuf> {
    Ok(app(py)?.getattr(intern!(py, "tempdir"))?.extract()?)
}

pub fn background(py: Python) -> Result<bool> {
    Ok(app(py)?.getattr(intern!(py, "background"))?.extract()?)
}

pub fn factory_startup(py: Python) -> Result<bool> {
    Ok(app(py)?
        .getattr(intern!(py, "factory_startup"))?
        .extract()?)
}

pub fn version_cycle(py: Python) -> Result<String> {
    Ok(app(py)?.getattr(intern!(py, "version_cycle"))?.extract()?)
}

pub fn version_string(py: Python) -> Result<String> {
    Ok(app(py)?.getattr(intern!(py, "version_string"))?.extract()?)
}

pub fn version(py: Python) -> Result<[u8; 3]> {
    Ok(app(py)?.getattr(intern!(py, "version"))?.extract()?)
}

pub fn version_file(py: Python) -> Result<[u8; 3]> {
    Ok(app(py)?.getattr(intern!(py, "version_file"))?.extract()?)
}

pub fn build_options(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(app(py)?.getattr(intern!(py, "build_options"))?)
}
