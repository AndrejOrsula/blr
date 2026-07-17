//! Live smoke coverage for the read-only `bpy.utils` path/resource queries.
//!
//! These wrappers have no other callers in the crate, so this test is their only end-to-end
//! proof that they compose against the live module and extract to their declared Rust types.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `cargo test -p blr -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::bpy;
    use blr::prelude::*;
    use pyo3::prelude::*;
    use std::path::Path;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn bpy_utils_path_queries() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;

            // Each read-only query must call into `bpy.utils` and extract to its declared type
            // (success via `?` is the assertion). Resource-type strings use documented values.
            let _ = bpy::utils::blend_paths(py)?;
            let _ = bpy::utils::resource_path(py, "USER")?;
            let _ = bpy::utils::user_resource(py, "SCRIPTS")?;
            let _ = bpy::utils::system_resource(py, "SCRIPTS")?;
            let _ = bpy::utils::script_paths(py)?;
            let _ = bpy::utils::is_path_builtin(py, Path::new("/tmp"))?;
            Ok(())
        })
    }
}
