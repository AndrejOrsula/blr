//! Safe and idiomatic interface for a Blender project.
use crate::{
    bpy,
    error::BlError,
    export::{BlendExport, BlendExporter},
    import::{BlendImport, BlendImporter},
    result::Result,
    runtime::BlenderSession,
    utils::observability::redacted_path,
};
use pyo3::{
    intern,
    types::{PyDict, PyDictMethods},
};
use std::path::{Path, PathBuf};

fn log_lifecycle_result<T>(result: &Result<T>) {
    match result {
        Ok(_) => tracing::info!("project lifecycle operation completed"),
        // Dynamic operator failures already own their warning at `bpy::ops_call`; this event keeps
        // the high-level lifecycle outcome without emitting a duplicate warning.
        Err(error) => tracing::debug!(error = %error, "project lifecycle operation failed"),
    }
}

/// Blender project using the Python API of Blender.
///
///
/// # Examples
///
/// ```no_run
/// use blr::{BlendProject, BlenderSession};
///
/// let session = BlenderSession::initialize().unwrap();
/// let blender_project = BlendProject::empty(&session).unwrap();
/// ```
///
/// # Remarks
///
/// The Python API of Blender is not thread-safe. Therefore, this type is neither `Send` nor `Sync`,
/// and every instance is pinned to the owner thread recorded by its [`BlenderSession`]. There is
/// no single-instance limit — multiple sessions and `BlendProject`s may coexist on that thread.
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
    session: BlenderSession,
}

impl BlendProject {
    /// Returns a new empty `BlendProject` loaded from Blender's factory settings.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not valid or if Blender rejects the factory-settings
    /// operation. Exceptions from the Python API of Blender are propagated.
    pub fn empty(session: &BlenderSession) -> Result<Self> {
        let span = tracing::info_span!("blr.project.lifecycle", operation = "empty");
        let _entered = span.enter();
        let result: Result<Self> = (|| {
            session.with_python(|access| {
                let py = access.raw_python();
                let kwargs = PyDict::new(py);
                kwargs.set_item(intern!(py, "use_empty"), true)?;
                bpy::ops_call(py, "wm", "read_factory_settings", &kwargs)?;
                Ok(())
            })?;

            Ok(Self {
                session: session.clone(),
            })
        })();
        log_lifecycle_result(&result);
        result
    }

    /// Returns a new instance of `BlendProject` from a Blender project `filepath`.
    ///
    /// # Arguments
    ///
    /// * `filepath` - The path to the Blender project file.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not valid, if the given `filepath` does not point to a
    /// valid file, or if Blender rejects the open operation. Exceptions from the Python API of
    /// Blender are propagated.
    pub fn open(session: &BlenderSession, filepath: impl AsRef<Path>) -> Result<Self> {
        let filepath = filepath.as_ref();
        let span = tracing::info_span!(
            "blr.project.lifecycle",
            operation = "open",
            file_name = %redacted_path(filepath),
        );
        let _entered = span.enter();
        let result: Result<Self> = (|| {
            if !filepath.is_file() {
                return Err(BlError::ValueError(format!(
                    "Filepath '{}' does not point to a valid file.",
                    filepath.display()
                )));
            }

            session.with_python(|access| {
                let py = access.raw_python();
                let kwargs = PyDict::new(py);
                kwargs.set_item(intern!(py, "filepath"), bpy::filepath_arg(filepath)?)?;
                bpy::ops_call(py, "wm", "open_mainfile", &kwargs)?;
                Ok(())
            })?;

            Ok(Self {
                session: session.clone(),
            })
        })();
        log_lifecycle_result(&result);
        result
    }

    /// Saves the current Blender project to a given `filepath`.
    ///
    /// # Arguments
    ///
    /// * `filepath` - The path to the Blender project file.
    ///
    /// # Errors
    ///
    /// Returns an error if the given `filepath` is not valid or if Blender rejects the save
    /// operation. Exceptions from the Python API of Blender are propagated.
    pub fn save(&self, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        let span = tracing::info_span!(
            "blr.project.lifecycle",
            operation = "save",
            file_name = %redacted_path(filepath.as_ref()),
        );
        let _entered = span.enter();
        let result: Result<PathBuf> = (|| {
            let filepath = Self::check_save_filepath(filepath)?;

            self.session.with_python(|access| {
                let py = access.raw_python();
                let kwargs = PyDict::new(py);
                kwargs.set_item(
                    intern!(py, "filepath"),
                    bpy::filepath_arg(filepath.as_path())?,
                )?;
                bpy::ops_call(py, "wm", "save_mainfile", &kwargs)?;
                Ok(())
            })?;

            Ok(filepath)
        })();
        log_lifecycle_result(&result);
        result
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
    /// Furthermore, exceptions from the Python API of Blender are propagated. The importer is
    /// invoked only after this project's session has accepted the owner-thread access.
    pub fn import<E: BlendImport>(&self, importer: E, filepath: impl AsRef<Path>) -> Result<()> {
        let filepath = filepath.as_ref();
        self.session
            .with_python(|access| importer.import(access, filepath))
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
    pub fn import_default(&self, filepath: impl AsRef<Path>) -> Result<()> {
        let importer = BlendImporter::from_filepath_extension(&filepath)?;
        let filepath = filepath.as_ref();
        self.session
            .with_python(|access| importer.import(access, filepath))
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
        exporter: E,
        filepath: impl AsRef<Path>,
    ) -> Result<PathBuf> {
        let filepath = filepath.as_ref();
        self.session
            .with_python(|access| exporter.export(access, filepath))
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
    pub fn export_default(&self, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        let exporter = BlendExporter::from_filepath_extension(&filepath)?;
        let filepath = filepath.as_ref();
        self.session
            .with_python(|access| exporter.export(access, filepath))
    }

    pub(crate) fn session(&self) -> &BlenderSession {
        &self.session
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
