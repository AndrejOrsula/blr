//! Helpers for running `bpy` Python code and scripts from Rust.
use crate::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::utils::python_helpers;
use pyo3::types::{PyDict, PyModule};
use std::ffi::CString;
use std::fs;
use std::path::Path;

/// Run Python code that uses the Python API of Blender (`bpy`).
///
/// Code from a Python script can either be included at compile time using the
/// `std::include_str!` macro or at runtime using `std::fs::read_to_string` function.
///
/// # Security
///
/// Only pass trusted code. The code runs unrestricted in the embedding process with full access
/// to `bpy`, the Python standard library, the file system, the network and native extensions;
/// `blr` performs no sandboxing, filtering or validation. Never forward user- or network-supplied
/// text to this function; expose a fixed, allowlisted set of operations instead.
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
/// Multi-line scripts work the same way; `include_str!("script.py")` yields an equivalent
/// `&'static str` from a file next to the calling source.
///
/// ```no_run
/// use blr::{utils::python::run_bpy_code, BlenderSession};
///
/// const CODE: &str = r#"
/// bpy.ops.mesh.primitive_cube_add(size=2.0)
/// print(f"Objects: {len(bpy.data.objects)}")
/// "#;
///
/// fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
///     let code = CODE;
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
    python_helpers::finish_with_cleanup(result, access.ensure_live())
}

/// Run a Python script that uses the Python API of Blender (`bpy`).
///
/// The script is read from the given file path at runtime.
///
/// # Security
///
/// Only run trusted scripts. The script runs unrestricted in the embedding process, exactly as
/// with [`run_bpy_code`]; `blr` performs no sandboxing, filtering or validation of its contents.
/// Never pass a path whose contents an untrusted party can choose or modify.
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

    run_bpy_code(access, &fs::read_to_string(filepath)?)
}
