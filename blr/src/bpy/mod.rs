//! Low-level bindings for the Python module of Blender ([`bpy`](https://docs.blender.org/api/latest/)).
//!
//! PORT (pyo3 0.29 + blr_sys): `bpy.data`, `bpy.types` and `bpy.ops` are provided by the
//! generated [`blr_sys`] crate. `app`, `context`, `utils` keep hand bindings, ported to the
//! pyo3 0.29 `Bound` API; `context` additionally carries a Blender-specific dynamic-member
//! manifest ([`context_manifest`]) for the members absent from the RNA `Context` type.
#![allow(clippy::too_many_arguments)]

pub mod app;
pub mod context;
pub mod context_manifest;
pub mod utils;

// Generated entry point + newtypes from `blr_sys`.
/// Re-export of `blr_sys::bpy::data` — `bpy.data` access (data-blocks, collections, etc.).
pub use blr_sys::bpy::data;
pub use blr_sys::bpy::types::*;
// Convenience re-export so `blr::bpy::evaluated_depsgraph_get` is the stable public path.
pub use context::evaluated_depsgraph_get;

use pyo3::{intern, prelude::*, types::PyDict};
use std::path::Path;

/// Converts a filesystem path into the `str` a Blender operator's `filepath` argument requires.
///
/// Blender operator properties reject Python path-like objects — passing a `Path` straight
/// through pyo3 yields a `PosixPath`, which the operator rejects with
/// `"filepath expected a string type, not PosixPath"` — so the path must be handed over as a
/// plain `str`. Errors if the path is not valid UTF-8 (consistent with this crate's other
/// path handling).
pub(crate) fn filepath_arg(path: &Path) -> crate::result::Result<&str> {
    path.to_str().ok_or_else(|| {
        crate::error::BlError::ValueError(format!(
            "Filepath is not valid UTF-8: '{}'",
            path.display()
        ))
    })
}

/// Calls a Blender operator `bpy.ops.<module>.<op>(**kwargs)` via dynamic attribute access.
///
/// `blr_sys` emits operators as all-positional, every-argument-required functions, which makes
/// them unusable for the sparse/builder-style calls this crate performs. Going through
/// `getattr` + a keyword dict lets Python fill operator defaults for the omitted fields.
pub(crate) fn ops_call<'py>(
    py: Python<'py>,
    module: &str,
    op: &str,
    kwargs: &Bound<'py, PyDict>,
) -> PyResult<Bound<'py, PyAny>> {
    let function = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "ops"))?
        .getattr(module)?
        .getattr(op)?;
    function.call((), Some(kwargs))
}
