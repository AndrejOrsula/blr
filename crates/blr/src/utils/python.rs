//! Helpers for running `bpy` Python code and scripts from Rust.
use crate::{BlError, result::Result, runtime::SessionAccess};
use pyo3::{prelude::*, types::PyDict};
use std::{ffi::CString, fs::read_to_string, path::Path};

/// Run Python code that uses the Python API of Blender (`bpy`).
///
/// Code from a Python script can either be included at compile time using the
/// `std::include_str!` macro or at runtime using `std::fs::read_to_string` function.
///
/// # Errors
///
/// Returns [`BlError::ValueError`] when `code` contains an interior NUL byte, and
/// [`BlError::PyError`] when `bpy` cannot be imported or the code raises a Python exception,
/// including a `SyntaxError`.
///
/// # Examples
///
/// ```no_run
/// use blr::{utils::python::run_bpy_code, BlenderSession};
///
/// let session = BlenderSession::initialize().unwrap();
/// session
///     .with_python(|access| {
///         run_bpy_code(access, "print(f'Blender version: {bpy.app.version}')")?;
///         Ok(())
///     })
///     .unwrap();
/// ```
///
/// ```no_compile
/// use blr::{utils::python::run_bpy_code, BlenderSession};
///
/// let code = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/python/test.py"));
///
/// let session = BlenderSession::initialize().unwrap();
/// session
///     .with_python(|access| {
///         run_bpy_code(access, code)?;
///         Ok(())
///     })
///     .unwrap();
/// ```
pub fn run_bpy_code(access: SessionAccess<'_, '_>, code: &str) -> Result<()> {
    let py = access.checked_python()?;
    // Ensure that `bpy` module is in globals
    let globals = PyDict::new(py);
    globals.set_item("bpy", PyModule::import(py, "bpy")?)?;

    // Run the code
    let code = CString::new(code).map_err(|err| {
        BlError::ValueError(format!("Python code contains an interior NUL byte: {err}"))
    })?;
    let result = py
        .run(code.as_c_str(), Some(&globals), None)
        .map_err(BlError::from);
    crate::utils::pyx::finish_with_cleanup(result, access.ensure_live())
}

/// Run a Python script that uses the Python API of Blender (`bpy`).
///
/// The script is read from the given file path at runtime.
///
/// # Errors
///
/// Returns [`BlError::ValueError`] when `filepath` is not an existing file and
/// [`BlError::IoError`] when it cannot be read as UTF-8 text; otherwise returns the errors of
/// [`run_bpy_code`] for the script contents.
///
/// # Examples
///
/// ```no_run
/// use blr::{utils::python::run_bpy_script, BlenderSession};
///
/// let session = BlenderSession::initialize().unwrap();
/// session
///     .with_python(|access| {
///         run_bpy_script(access, "test.py")?;
///         Ok(())
///     })
///     .unwrap();
/// ```
pub fn run_bpy_script(access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<()> {
    let filepath = filepath.as_ref();
    if !filepath.is_file() {
        return Err(BlError::ValueError(format!(
            "Filepath '{}' does not point to a valid file.",
            filepath.display()
        )));
    }

    run_bpy_code(access, &read_to_string(filepath)?)
}
