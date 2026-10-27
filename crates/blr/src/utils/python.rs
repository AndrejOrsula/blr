//! Helpers for running `bpy` Python code and scripts from Rust.
use crate::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use pyo3::types::{PyDict, PyModule};
use std::ffi::CString;
use std::path::Path;

/// Run Python code that uses the Python API of Blender (`bpy`).
///
/// Code from a Python script can either be included at compile time using the
/// `std::include_str!` macro or at runtime using `std::fs::read_to_string` function.
///
/// # Errors
///
/// Returns [`BlError::ValueError`] when `code` contains an interior NUL byte or access is used
/// off the owner thread, and [`BlError::DependencyError`] when the runtime has been invalidated.
/// Returns [`BlError::PyError`] when `bpy` cannot be imported or set up, or the code raises a
/// Python exception, including a `SyntaxError`. If code execution and the final liveness check
/// both fail, returns [`BlError::PrimaryAndCleanup`] with both errors.
///
/// # Examples
///
/// ```no_run
/// use blr::{utils::python::run_bpy_code, BlenderSession};
///
/// fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
///     let session = BlenderSession::initialize()?;
///     session.with_python(|access| {
///         run_bpy_code(access, "print(f'Blender version: {bpy.app.version}')")?;
///         Ok(())
///     })?;
///     Ok(())
/// }
/// ```
///
/// ```no_compile
/// use blr::{utils::python::run_bpy_code, BlenderSession};
///
/// fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
///     let code = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/python/test.py"));
///     let session = BlenderSession::initialize()?;
///     session.with_python(|access| {
///         run_bpy_code(access, code)?;
///         Ok(())
///     })?;
///     Ok(())
/// }
/// ```
pub fn run_bpy_code(access: SessionAccess<'_, '_>, code: &str) -> Result<()> {
    use pyo3::types::PyDictMethods;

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
    crate::utils::python_helpers::finish_with_cleanup(result, access.ensure_live())
}

/// Run a Python script that uses the Python API of Blender (`bpy`).
///
/// The script is read from the given file path at runtime.
///
/// # Errors
///
/// Returns [`BlError::ValueError`] when `filepath` does not identify a file, and
/// [`BlError::IoError`] when it cannot be read as UTF-8 text. Otherwise, returns any error from
/// [`run_bpy_code`] for the script contents.
///
/// # Examples
///
/// ```no_run
/// use blr::{utils::python::run_bpy_script, BlenderSession};
///
/// fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
///     let session = BlenderSession::initialize()?;
///     session.with_python(|access| {
///         run_bpy_script(access, "test.py")?;
///         Ok(())
///     })?;
///     Ok(())
/// }
/// ```
pub fn run_bpy_script(access: SessionAccess<'_, '_>, filepath: impl AsRef<Path>) -> Result<()> {
    let filepath = filepath.as_ref();
    if !filepath.is_file() {
        return Err(BlError::ValueError(format!(
            "Filepath '{}' does not point to a valid file.",
            filepath.display()
        )));
    }

    run_bpy_code(access, &std::fs::read_to_string(filepath)?)
}
