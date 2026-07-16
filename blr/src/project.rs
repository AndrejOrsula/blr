//! Safe and idiomatic interface for a Blender project.
use crate::{
    bpy,
    error::BlError,
    export::{BlendExport, BlendExporter},
    import::{BlendImport, BlendImporter},
    result::Result,
};
use pyo3::{intern, prelude::*, types::PyDict};
use std::path::{Path, PathBuf};

/// Blender project using the Python API of Blender.
///
///
/// # Examples
///
/// ```no_run
/// use blr::BlendProject;
///
/// let blender_project = pyo3::Python::attach(|py| {
///    BlendProject::empty(py).unwrap()
/// });
/// ```
///
/// # Remarks
///
/// The Python API of Blender is not thread-safe. Therefore, this type is neither `Send` nor `Sync`,
/// and every instance is pinned to the thread on which the first `BlendProject` was created:
/// constructing one from any other thread returns an error. (There is no single-instance limit —
/// multiple `BlendProject`s may coexist on that one thread.)
///
/// Therefore, the following examples fail to compile:
///
/// ```compile_fail
/// use blr::BlendProject;
///
/// const fn trait_impls_noop_send<T: Send>() {}
/// trait_impls_noop_send::<BlendProject>();
/// ```
///
/// ```compile_fail
/// use blr::BlendProject;
///
/// const fn trait_impls_noop_sync<T: Sync>() {}
/// trait_impls_noop_sync::<BlendProject>();
/// ```
#[derive(Clone, Debug)]
pub struct BlendProject {
    /// The Python API of Blender is not thread-safe, so this type is neither `Send` nor `Sync`
    no_send_sync: std::marker::PhantomData<*const ()>,
}

impl BlendProject {
    /// Returns a new empty `BlendProject` loaded from Blender's factory settings.
    ///
    /// # Errors
    ///
    /// Returns an error if the requirements for the Python API of Blender are not met
    /// or if called from a thread other than the one that first instantiated this type.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    pub fn empty(py: Python) -> Result<Self> {
        crate::thread_safety::ensure_thread_safety()?;
        crate::utils::requirements::ensure_bpy_requirements()?;

        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "use_empty"), true)?;
        bpy::ops_call(py, "wm", "read_factory_settings", &kwargs)?;

        Ok(Self {
            no_send_sync: std::marker::PhantomData,
        })
    }

    /// Returns a new instance of `BlendProject` from a Blender project `filepath`.
    ///
    /// # Arguments
    ///
    /// * `filepath` - The path to the Blender project file.
    ///
    /// # Errors
    ///
    /// Returns an error if the requirements for the Python API of Blender are not met
    /// or if called from a thread other than the one that first instantiated this type.
    /// Error is also returned if the given `filepath` does not point to a valid file.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    pub fn open(py: Python, filepath: impl AsRef<Path>) -> Result<Self> {
        crate::thread_safety::ensure_thread_safety()?;
        crate::utils::requirements::ensure_bpy_requirements()?;

        let filepath = filepath.as_ref();
        if !filepath.is_file() {
            return Err(BlError::ValueError(format!(
                "Filepath '{}' does not point to a valid file.",
                filepath.display()
            )));
        }

        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "filepath"), bpy::filepath_arg(filepath)?)?;
        bpy::ops_call(py, "wm", "open_mainfile", &kwargs)?;

        Ok(Self {
            no_send_sync: std::marker::PhantomData,
        })
    }

    /// Saves the current Blender project to a given `filepath`.
    ///
    /// # Arguments
    ///
    /// * `filepath` - The path to the Blender project file.
    ///
    /// # Errors
    ///
    /// Returns an error if the given `filepath` is not valid.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    pub fn save(&self, py: Python, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        let filepath = Self::check_save_filepath(filepath)?;

        let kwargs = PyDict::new(py);
        kwargs.set_item(
            intern!(py, "filepath"),
            bpy::filepath_arg(filepath.as_path())?,
        )?;
        bpy::ops_call(py, "wm", "save_mainfile", &kwargs)?;

        Ok(filepath)
    }

    /// Imports an asset from a given `filepath` into the current Blender project using a given `importer`.
    ///
    /// # Arguments
    ///
    /// * `importer` - The importer configuration to use.
    /// * `filepath` - The path to the imported file.
    ///
    /// # Errors
    ///
    /// Returns an error if the given `filepath` is not valid.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    pub fn import<E: BlendImport>(
        &self,
        py: Python<'_>,
        importer: E,
        filepath: impl AsRef<Path>,
    ) -> Result<()> {
        importer.import(py, filepath)
    }

    /// Imports an asset into the current Blender project from a given `filepath`. The importer is
    /// determined by the file extension of the given `filepath` and used with default settings.
    ///
    /// # Arguments
    ///
    /// * `filepath` - The path to the imported file.
    ///
    /// # Errors
    ///
    /// Returns an error if the given `filepath` is not valid or if it cannot be mapped to a
    /// supported importer.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    pub fn import_default(&self, py: Python<'_>, filepath: impl AsRef<Path>) -> Result<()> {
        BlendImporter::from_filepath_extension(&filepath)?.import(py, &filepath)
    }

    /// Exports the current Blender project to a given `filepath` using a given `exporter`.
    ///
    /// # Arguments
    ///
    /// * `exporter` - The exporter configuration to use.
    /// * `filepath` - The path to the exported file.
    ///
    /// # Errors
    ///
    /// Returns an error if the given `filepath` is not valid.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    pub fn export<E: BlendExport>(
        &self,
        py: Python<'_>,
        exporter: E,
        filepath: impl AsRef<Path>,
    ) -> Result<PathBuf> {
        exporter.export(py, filepath)
    }

    /// Exports the current Blender project to a given `filepath`. The exporter is determined
    /// by the file extension of the given `filepath` and used with default settings.
    ///
    /// # Arguments
    ///
    /// * `filepath` - The path to the exported file.
    ///
    /// # Errors
    ///
    /// Returns an error if the given `filepath` is not valid or if it cannot be mapped to a
    /// supported exporter.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    pub fn export_default(&self, py: Python<'_>, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        BlendExporter::from_filepath_extension(&filepath)?.export(py, &filepath)
    }

    fn check_save_filepath(filepath: impl AsRef<Path>) -> Result<PathBuf> {
        let filepath = filepath.as_ref();

        if filepath.as_os_str().is_empty() {
            return Err(BlError::ValueError("Filepath cannot be empty".to_string()));
        }

        if filepath.is_dir() {
            return Err(BlError::ValueError(format!(
                "Filepath cannot be a directory: '{}'",
                filepath.display()
            )));
        }

        match filepath.extension() {
            Some(invalid_ext) if !invalid_ext.eq_ignore_ascii_case("blend") => {
                Err(BlError::ValueError(format!(
                    "Invalid file extension (expected: 'blend', actual: '{invalid_ext}')",
                    invalid_ext = invalid_ext.to_string_lossy()
                )))
            }
            _ => Ok(filepath.with_extension("blend")),
        }
    }
}

impl Default for BlendProject {
    /// Returns a new instance of `BlendProject` with the default factory settings loaded.
    ///
    /// # Panics
    ///
    /// The instantiation panics if the requirements for the Python API of Blender are not met
    /// or if called from a thread other than the one that first instantiated this type.
    /// Furthermore, exceptions from the Python API of Blender are propagated.
    fn default() -> Self {
        crate::thread_safety::ensure_thread_safety().unwrap();
        crate::utils::requirements::ensure_bpy_requirements().unwrap();

        Python::attach(|py| {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "use_empty"), false).unwrap();
            bpy::ops_call(py, "wm", "read_factory_settings", &kwargs).unwrap();
        });

        Self {
            no_send_sync: std::marker::PhantomData,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;

    #[test]
    fn trait_impls() {
        // Arrange
        const fn trait_impls_noop<T: Sized + Unpin + Clone + Debug>() {}

        // Act (successful compilation serves as the assertion)
        trait_impls_noop::<BlendProject>();
    }
}
