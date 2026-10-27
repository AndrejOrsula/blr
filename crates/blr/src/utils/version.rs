//! `bpy` version query helpers.
use crate::bpy;
use crate::result::Result;
use crate::runtime::SessionAccess;
use pyo3::Python;
use semver::Version;

pub(crate) fn bpy_version_raw(py: Python<'_>) -> Result<Version> {
    let bpy_version = bpy::app::version(py)?;
    Ok(Version::new(
        u64::from(bpy_version[0]),
        u64::from(bpy_version[1]),
        u64::from(bpy_version[2]),
    ))
}

/// Returns the version of the Python module of Blender (`bpy`).
///
/// # Errors
///
/// Returns [`BlError::ValueError`](crate::BlError::ValueError) if called off the owner thread,
/// [`BlError::DependencyError`](crate::BlError::DependencyError) if the Blender runtime session
/// has been invalidated, and [`BlError::PyError`](crate::BlError::PyError) if `bpy.app.version`
/// cannot be read or is not three integers that each fit in a `u8`.
pub fn bpy_version(access: SessionAccess<'_, '_>) -> Result<Version> {
    bpy_version_raw(access.checked_python()?)
}

/// Returns the major version of the Python module of Blender (`bpy`).
///
/// # Errors
///
/// Returns [`BlError::ValueError`](crate::BlError::ValueError) if called off the owner thread,
/// [`BlError::DependencyError`](crate::BlError::DependencyError) if the Blender runtime session
/// has been invalidated, and [`BlError::PyError`](crate::BlError::PyError) if `bpy.app.version`
/// cannot be read or is not three integers that each fit in a `u8`.
pub fn bpy_version_major(access: SessionAccess<'_, '_>) -> Result<u8> {
    let py = access.checked_python()?;
    Ok(bpy::app::version(py)?[0])
}

/// Returns the minor version of the Python module of Blender (`bpy`).
///
/// # Errors
///
/// Returns [`BlError::ValueError`](crate::BlError::ValueError) if called off the owner thread,
/// [`BlError::DependencyError`](crate::BlError::DependencyError) if the Blender runtime session
/// has been invalidated, and [`BlError::PyError`](crate::BlError::PyError) if `bpy.app.version`
/// cannot be read or is not three integers that each fit in a `u8`.
pub fn bpy_version_minor(access: SessionAccess<'_, '_>) -> Result<u8> {
    let py = access.checked_python()?;
    Ok(bpy::app::version(py)?[1])
}

/// Returns the patch (version) of the Python module of Blender (`bpy`).
///
/// # Errors
///
/// Returns [`BlError::ValueError`](crate::BlError::ValueError) if called off the owner thread,
/// [`BlError::DependencyError`](crate::BlError::DependencyError) if the Blender runtime session
/// has been invalidated, and [`BlError::PyError`](crate::BlError::PyError) if `bpy.app.version`
/// cannot be read or is not three integers that each fit in a `u8`.
pub fn bpy_version_patch(access: SessionAccess<'_, '_>) -> Result<u8> {
    let py = access.checked_python()?;
    Ok(bpy::app::version(py)?[2])
}
