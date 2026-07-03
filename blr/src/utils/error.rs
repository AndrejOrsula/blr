//! Error type for `blr` operations.
use thiserror::Error;

/// Error type returned by fallible `blr` operations.
#[derive(Error, Debug)]
pub enum BlError {
    /// A required `derive_builder`-generated builder field was not set before building.
    #[error(transparent)]
    BuilderUninitializedFieldError(#[from] derive_builder::UninitializedFieldError),

    /// A required external dependency (e.g. `bpy` module or the Blender binary) was not found
    /// or does not meet the version requirement.
    #[error("Dependency error: {0}")]
    DependencyError(String),

    /// An I/O error from the standard library.
    #[error(transparent)]
    IoError(#[from] std::io::Error),

    /// A Python-level error propagated via `pyo3`.
    #[error(transparent)]
    PyError(#[from] pyo3::PyErr),

    /// A type mismatch or invalid downcast.
    #[error("Type error: {0}")]
    TypeError(String),

    /// An invalid value was provided or returned by `bpy`.
    #[error("Value error: {0}")]
    ValueError(String),
}

impl From<BlError> for pyo3::PyErr {
    fn from(e: BlError) -> Self {
        match e {
            BlError::BuilderUninitializedFieldError(e) => {
                pyo3::exceptions::PyValueError::new_err(e.to_string())
            }
            BlError::DependencyError(e) => pyo3::exceptions::PyImportError::new_err(e),
            BlError::IoError(e) => pyo3::exceptions::PyIOError::new_err(e),
            BlError::PyError(e) => e,
            BlError::TypeError(e) => pyo3::exceptions::PyTypeError::new_err(e),
            BlError::ValueError(e) => pyo3::exceptions::PyValueError::new_err(e),
        }
    }
}
