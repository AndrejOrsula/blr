//! [`BlendProject`]: creating, opening and saving a `.blend` project, and importing into or
//! exporting from it.

use crate::bpy;
use crate::error::BlError;
use crate::export::{BlendExport, BlendExporter, GltfExporter};
use crate::gltf::{self, GlbConversionError, GlbExportReport, GlbImportReport};
use crate::import::{BlendImport, BlendImporter, GltfImporter};
use crate::result::Result;
use crate::runtime::{BlenderSession, SessionAccess};
use crate::utils::observability;
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use pyo3::{Python, intern};
use std::path::{Path, PathBuf};
use std::result;

/// Blender project using the Python API of Blender.
///
///
/// # Examples
///
/// ```no_run
/// use blr::{BlendProject, BlenderSession};
///
/// fn main() -> blr::BlResult<()> {
///     let session = BlenderSession::initialize()?;
///     let _blender_project = BlendProject::empty(&session)?;
///     Ok(())
/// }
/// ```
///
/// # Remarks
///
/// The Python API of Blender is not thread-safe. Therefore, this type is neither `Send` nor `Sync`,
/// and every instance is pinned to the owner thread recorded by its [`BlenderSession`]. There is
/// no single-instance limit — multiple sessions and `BlendProject`s may coexist on that thread.
/// A project captures the document epoch at construction. Every facade operation validates that
/// epoch before entering Blender, so a handle from a replaced or failed document returns
/// [`BlError::StaleDocument`] instead of touching the new document.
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
    pub(super) epoch: u64,
}

fn log_lifecycle_result<T>(result: &Result<T>) {
    match result {
        Ok(_) => tracing::info!("project lifecycle operation completed"),
        // Dynamic operator failures already own their warning at `bpy::ops_call`; this event keeps
        // the high-level lifecycle outcome without emitting a duplicate warning.
        Err(error) => tracing::debug!(
            status = "error",
            category = error.tracing_category(),
            "project lifecycle operation failed"
        ),
    }
}

#[cfg(test)]
mod tracing_tests {
    use crate::error::BlError;
    use crate::result;
    use crate::utils::test_tracing;

    #[test]
    fn lifecycle_failure_trace_omits_path_but_returned_error_keeps_it() {
        let secret_path = "/private/example/user/project/missing.blend";
        let result: result::Result<()> = Err(BlError::ValueError(format!(
            "Filepath '{secret_path}' does not point to a valid file."
        )));

        let ((), capture) = test_tracing::with_capture(|| super::log_lifecycle_result(&result));
        let events = capture.events_named("project lifecycle operation failed");
        let [event] = events.as_slice() else {
            panic!("expected one project lifecycle failure event: {capture:?}");
        };

        assert_eq!(event.field("status"), Some("error"));
        assert_eq!(event.field("category"), Some("value"));
        assert!(
            event.field("error").is_none(),
            "lifecycle failure event must omit the error field"
        );
        assert!(
            !format!("{event:?}").contains(secret_path),
            "lifecycle failure event must omit the private filepath"
        );
        assert!(
            result
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains(secret_path),
            "returned lifecycle error must retain the private filepath"
        );
    }
}

/// Resolves and polls a load operator before the document becomes transitioning.
///
/// Attribute lookup and Blender's context poll are pre-dispatch checks: neither invokes the
/// operator body, so an error here can leave the current ready document usable. The call itself
/// is intentionally repeated by [`bpy::ops_call`] after the transition starts; anything that
/// changes between these checks and dispatch is an ambiguous load and therefore invalidates the
/// old project.
fn preflight_load_operator(py: Python<'_>, module: &str, operator: &str) -> Result<()> {
    let function = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "ops"))?
        .getattr(module)?
        .getattr(operator)?;
    let poll = function.getattr(intern!(py, "poll"))?;
    if !poll.call0()?.extract::<bool>()? {
        return Err(BlError::ValueError(format!(
            "Blender operator {module}.{operator} poll failed before dispatch"
        )));
    }
    Ok(())
}

impl BlendProject {
    #[cfg(test)]
    pub(crate) fn from_session_epoch_for_test(session: &BlenderSession, epoch: u64) -> Self {
        Self {
            session: session.clone(),
            epoch,
        }
    }

    /// Returns a new empty `BlendProject` loaded from Blender's factory settings.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not valid or if Blender rejects the factory-settings
    /// operation. Exceptions from the Python API of Blender are propagated. If an operation or
    /// transition failure also encounters a cache-cleanup failure, both errors are retained in
    /// [`BlError::PrimaryAndCleanup`].
    pub fn empty(session: &BlenderSession) -> Result<Self> {
        let span = tracing::info_span!("blr.project.lifecycle", operation = "empty");
        let _entered = span.enter();
        let result: Result<Self> = (|| {
            let mut transition = session.document_transition_guard();
            session.with_python_runtime(|access| {
                let py = access.checked_python()?;
                preflight_load_operator(py, "wm", "read_factory_settings")
            })?;
            transition.begin()?;
            let operation = session.with_python_transition(|access| {
                let py = access.checked_python()?;
                let kwargs = PyDict::new(py);
                kwargs.set_item(intern!(py, "use_empty"), true)?;
                access.ensure_live()?;
                bpy::ops_call(py, "wm", "read_factory_settings", &kwargs)?;
                Ok(())
            });
            if let Err(error) = operation {
                return Err(transition.fail_with_primary(error));
            }
            transition.finish()?;

            Ok(Self {
                session: session.clone(),
                epoch: session.current_document_epoch()?,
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
    /// # Security
    ///
    /// The file is opened with `use_scripts=False`, so Python text blocks registered to run on load
    /// (`use_module`) and scripted-expression drivers are never auto-executed, even when Blender's
    /// `filepaths.use_scripts_auto_execute` preference is enabled; Blender reports the blocked
    /// script through `bpy.app.autoexec_fail`. Auto-execution stays disabled for the opened
    /// document, so scripted-expression drivers added to it afterwards do not evaluate either.
    /// Opening a `.blend` still parses untrusted input in a native process; this does not sandbox
    /// Blender itself.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is not valid, if the given `filepath` does not point to a
    /// valid file, or if Blender rejects the open operation. Exceptions from the Python API of
    /// Blender are propagated. If an operation or transition failure also encounters a
    /// cache-cleanup failure, both errors are retained in [`BlError::PrimaryAndCleanup`].
    pub fn open(session: &BlenderSession, filepath: impl AsRef<Path>) -> Result<Self> {
        let filepath = filepath.as_ref();
        let span = tracing::info_span!(
            "blr.project.lifecycle",
            operation = "open",
            file_name = %observability::redacted_path(filepath),
        );
        let _entered = span.enter();
        let result: Result<Self> = (|| {
            if !filepath.is_file() {
                return Err(BlError::ValueError(format!(
                    "Filepath '{}' does not point to a valid file.",
                    filepath.display()
                )));
            }

            let mut transition = session.document_transition_guard();
            session.with_python_runtime(|access| {
                let py = access.checked_python()?;
                bpy::filepath_arg(filepath)?;
                preflight_load_operator(py, "wm", "open_mainfile")
            })?;
            transition.begin()?;
            let operation = session.with_python_transition(|access| {
                let py = access.checked_python()?;
                let kwargs = PyDict::new(py);
                kwargs.set_item(intern!(py, "filepath"), bpy::filepath_arg(filepath)?)?;
                // Explicit `False` overrides the auto-execute preference, so embedded scripts in
                // the opened file never run.
                kwargs.set_item(intern!(py, "use_scripts"), false)?;
                access.ensure_live()?;
                bpy::ops_call(py, "wm", "open_mainfile", &kwargs)?;
                Ok(())
            });
            if let Err(error) = operation {
                return Err(transition.fail_with_primary(error));
            }
            transition.finish()?;

            Ok(Self {
                session: session.clone(),
                epoch: session.current_document_epoch()?,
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
    /// An existing `.blend` extension is preserved exactly, including its casing. A lone filename
    /// exactly `.blend` (case-insensitively) is also preserved exactly, even though Rust reports
    /// no extension. Other missing extensions receive lowercase `.blend`; every other extension,
    /// including the empty extension in a trailing-dot path, is rejected.
    ///
    /// # Errors
    ///
    /// Returns an error if the given `filepath` is not valid or if Blender rejects the save
    /// operation. Exceptions from the Python API of Blender are propagated.
    pub fn save(&self, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        self.ensure_current()?;
        let span = tracing::info_span!(
            "blr.project.lifecycle",
            operation = "save",
            file_name = %observability::redacted_path(filepath.as_ref()),
        );
        let _entered = span.enter();
        let result: Result<PathBuf> = (|| {
            self.ensure_current()?;
            let filepath = Self::check_save_filepath(filepath)?;

            self.with_python(|access| {
                let py = access.checked_python()?;
                let kwargs = PyDict::new(py);
                kwargs.set_item(
                    intern!(py, "filepath"),
                    bpy::filepath_arg(filepath.as_path())?,
                )?;
                access.ensure_live()?;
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
    /// Delegates to `importer` after this project's session accepts owner-thread access.
    ///
    /// With the default [`BlendImport::import`] implementation, preflight errors are returned
    /// unchanged. Once the Blender operator may have been attempted, failures are returned as
    /// [`crate::BlError::PartialMutation`]; a Python exception is retained as its source. Custom
    /// implementations define their own error behavior.
    pub fn import<I: BlendImport>(&self, importer: &I, filepath: impl AsRef<Path>) -> Result<()> {
        self.ensure_current()?;
        let filepath = filepath.as_ref();
        self.with_python(|access| importer.import(access, filepath))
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
    /// Returns an error if `filepath` cannot be mapped to a supported importer or if preflight
    /// fails. Once the Blender operator may have been attempted, failures are returned as
    /// [`crate::BlError::PartialMutation`]; a Python exception is retained as its source.
    pub fn import_default(&self, filepath: impl AsRef<Path>) -> Result<()> {
        self.ensure_current()?;
        let importer = BlendImporter::from_filepath_extension(&filepath)?;
        let filepath = filepath.as_ref();
        self.with_python(|access| importer.import(access, filepath))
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
    /// Delegates to `exporter` after this project's session accepts owner-thread access.
    ///
    /// With the default [`BlendExport::export`] implementation, preflight errors are returned
    /// unchanged. Once the Blender operator may have been attempted, failures are returned as
    /// [`crate::BlError::PartialMutation`]; a Python exception is retained as its source. Custom
    /// implementations define their own error behavior.
    pub fn export<E: BlendExport>(
        &self,
        exporter: &E,
        filepath: impl AsRef<Path>,
    ) -> Result<PathBuf> {
        self.ensure_current()?;
        let filepath = filepath.as_ref();
        self.with_python(|access| exporter.export(access, filepath))
    }

    /// Exports a GLB and returns owned observations of the options, selected candidates and file.
    ///
    /// The candidate list does not prove Blender serialized every candidate. This method rejects
    /// an existing destination and validates the resulting fixed GLB header; its existence check
    /// does not make writing atomic. Blender writes by path, so the caller must keep the
    /// destination free of other writers for the call: a file another process creates or replaces
    /// there is observed as if Blender wrote it. Blender state and partial output are retained on
    /// failure.
    ///
    /// # Errors
    ///
    /// Returns a [`GlbConversionError`] whose `stage` locates the primary failure:
    /// [`gltf::GlbConversionStage::Preflight`] when this project is stale or the session cannot be
    /// entered, the exporter or destination is invalid (including a non-GLB format or an existing
    /// output), or the scene scale or selection cannot be observed; [`gltf::GlbConversionStage::Operation`] when the export
    /// call fails; [`gltf::GlbConversionStage::Observation`] when an observation after a successful export fails, including
    /// the GLB header check; and [`gltf::GlbConversionStage::DocumentValidation`] when this project becomes stale after a
    /// successful export. The partial report and observation errors are kept when available.
    pub fn export_glb_observed(
        &self,
        exporter: &GltfExporter,
        filepath: impl AsRef<Path>,
    ) -> result::Result<GlbExportReport, GlbConversionError<GlbExportReport>> {
        let result = self
            .with_python(|access| Ok(gltf::export_glb_observed(access, exporter, filepath)))
            .map_err(gltf::preflight_error)?;
        gltf::check_document_after(result, self.ensure_current())
    }

    /// Imports a GLB and returns owned descriptions of newly created objects and final selection.
    ///
    /// Object identity is compared only within this operation; reports contain no RNA pointers.
    /// Blender retains created objects and its resulting selection if conversion fails.
    ///
    /// Blender reopens `filepath` by path after the header check. The file's length and content
    /// hash are compared before and after the import, successful or not, so a replacement still
    /// in place when the import returns is reported; a replacement undone before that comparison
    /// is not, so the caller must keep the file free of other writers for the call.
    ///
    /// # Errors
    ///
    /// Returns a [`GlbConversionError`] whose `stage` locates the primary failure:
    /// [`gltf::GlbConversionStage::Preflight`] when this project is stale or the session cannot be
    /// entered, `filepath` is not a readable regular file with a `.glb` (or no) extension and a
    /// valid GLB header, the importer options are invalid, or the scene scale or objects cannot
    /// be observed; [`gltf::GlbConversionStage::Operation`] when the import call fails; [`gltf::GlbConversionStage::Observation`] when an observation after
    /// a successful import fails or the source file changed during it; and [`gltf::GlbConversionStage::DocumentValidation`]
    /// when this project becomes stale after a successful import. The partial report and
    /// observation errors, including a changed source after a failed import, are kept when
    /// available.
    pub fn import_glb_observed(
        &self,
        importer: &GltfImporter,
        filepath: impl AsRef<Path>,
    ) -> result::Result<GlbImportReport, GlbConversionError<GlbImportReport>> {
        let result = self
            .with_python(|access| Ok(gltf::import_glb_observed(access, importer, filepath)))
            .map_err(gltf::preflight_error)?;
        gltf::check_document_after(result, self.ensure_current())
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
    /// Returns an error if `filepath` cannot be mapped to a supported exporter or if preflight
    /// fails. Once the Blender operator may have been attempted, failures are returned as
    /// [`crate::BlError::PartialMutation`]; a Python exception is retained as its source.
    pub fn export_default(&self, filepath: impl AsRef<Path>) -> Result<PathBuf> {
        self.ensure_current()?;
        let exporter = BlendExporter::from_filepath_extension(&filepath)?;
        let filepath = filepath.as_ref();
        self.with_python(|access| exporter.export(access, filepath))
    }

    /// Attaches a safe project handle to the document currently exposed by Blender.
    ///
    /// This is the explicit recovery path after an ambiguous load failure, `load_post_fail`, or a
    /// successful raw/external load whose persistent callbacks advanced the document without a
    /// safe project owner. An externally advanced ready epoch is claimed exactly once; a ready
    /// epoch already owned by a safe project rejects duplicate attachment. The session-owned
    /// initial activation epoch is not evidence for this recovery path, including when activation
    /// raced an external load. It never resets the Python runtime. The runtime and persistent load
    /// handlers must still be valid; callers using raw Python remain responsible for liveness after
    /// removing them. A raw remove/load/exact-reinsert sequence cannot be certified after the fact
    /// and requires a fresh process before safe use resumes.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] while a document load is in progress or when the ready
    /// document is already owned by a safe project, and [`BlError::DependencyError`] when the
    /// runtime is invalidated. Calls off the owner thread, failed load-handler validation and
    /// Python exceptions from reading `bpy.data` are also returned as errors.
    pub fn attach_current(session: &BlenderSession) -> Result<Self> {
        let epoch = session.attach_current_document()?;
        Ok(Self {
            session: session.clone(),
            epoch,
        })
    }

    pub(super) fn ensure_current(&self) -> Result<()> {
        self.session.ensure_document(self.epoch)
    }

    pub(super) fn with_python<R>(
        &self,
        f: impl for<'py> FnOnce(SessionAccess<'_, 'py>) -> Result<R>,
    ) -> Result<R> {
        self.ensure_current()?;
        self.session.with_python_runtime(f)
    }

    pub(crate) fn session(&self) -> ProjectSession<'_> {
        ProjectSession { project: self }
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

        if filepath
            .file_name()
            .and_then(|file_name| file_name.to_str())
            .is_some_and(|file_name| file_name.eq_ignore_ascii_case(".blend"))
        {
            return Ok(filepath.to_path_buf());
        }

        match filepath.extension() {
            Some(invalid_ext) if !invalid_ext.eq_ignore_ascii_case("blend") => {
                Err(BlError::ValueError(format!(
                    "Invalid file extension (expected: 'blend', actual: '{invalid_ext}')",
                    invalid_ext = invalid_ext.to_string_lossy()
                )))
            }
            Some(_) => Ok(filepath.to_path_buf()),
            None => Ok(filepath.with_extension("blend")),
        }
    }
}

/// Project-bound session view used by the library loading extensions.
pub(crate) struct ProjectSession<'project> {
    project: &'project BlendProject,
}

impl ProjectSession<'_> {
    pub(crate) fn with_python<R>(
        &self,
        f: impl for<'py> FnOnce(SessionAccess<'_, 'py>) -> Result<R>,
    ) -> Result<R> {
        self.project.with_python(f)
    }

    /// Checks that the project still owns the current document, without touching Python.
    pub(crate) fn ensure_current(&self) -> Result<()> {
        self.project.ensure_current()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;
    use std::fs;

    #[test]
    fn trait_impls() {
        // Arrange
        const fn trait_impls_noop<T: Sized + Unpin + Clone + Debug>() {}

        // Act (successful compilation serves as the assertion)
        trait_impls_noop::<BlendProject>();
    }

    #[test]
    fn save_filepath_preserves_case_insensitive_blend_extension() {
        for path in ["scene.BLEND", "scene.BlEnD"] {
            assert_eq!(
                BlendProject::check_save_filepath(path).expect("valid blend filepath"),
                PathBuf::from(path)
            );
        }
    }

    #[test]
    fn save_filepath_appends_lowercase_blend_extension_when_absent() {
        // `save` returns this same normalized path after Blender accepts the operation; this
        // helper seam keeps the exact path contract testable without a live bpy runtime.
        assert_eq!(
            BlendProject::check_save_filepath("scene").expect("extensionless filepath"),
            PathBuf::from("scene.blend")
        );
    }

    #[test]
    fn save_filepath_preserves_lone_blend_filename_case_insensitively() {
        for path in [".blend", ".BLEND", "nested/.bLeNd"] {
            assert!(
                Path::new(path).extension().is_none(),
                "lone blend filename must have no parsed extension"
            );
            assert_eq!(
                BlendProject::check_save_filepath(path).expect("lone blend filename is valid"),
                PathBuf::from(path)
            );
        }
    }

    #[test]
    fn save_filepath_preserves_multi_suffix_path_and_extension_case() {
        assert_eq!(
            BlendProject::check_save_filepath("scene.backup.BlEnD")
                .expect("valid multi-suffix blend filepath"),
            PathBuf::from("scene.backup.BlEnD")
        );
    }

    #[test]
    fn save_filepath_rejects_trailing_dot_as_empty_extension() {
        // A trailing dot has a present, empty extension; it is not treated as an extensionless
        // path and therefore does not receive `.blend`.
        assert!(
            matches!(
                BlendProject::check_save_filepath("scene."),
                Err(BlError::ValueError(message))
                    if message == "Invalid file extension (expected: 'blend', actual: '')"
            ),
            "trailing-dot filepath must be rejected as an empty extension"
        );
    }

    #[test]
    fn save_filepath_rejects_non_blend_extension() {
        assert!(
            matches!(
                BlendProject::check_save_filepath("scene.blend1"),
                Err(BlError::ValueError(message))
                    if message == "Invalid file extension (expected: 'blend', actual: 'blend1')"
            ),
            "non-blend filepath extension must be rejected"
        );
    }

    #[test]
    fn save_filepath_rejects_directories() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let expected = format!(
            "Filepath cannot be a directory: '{}'",
            directory.path().display()
        );

        assert!(
            matches!(
                BlendProject::check_save_filepath(directory.path()),
                Err(BlError::ValueError(message)) if message == expected
            ),
            "directory filepath must be rejected"
        );
    }

    #[cfg(unix)]
    #[test]
    fn save_filepath_rejects_non_utf8_extension() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let filepath = PathBuf::from(OsString::from_vec(vec![
            b's', b'c', b'e', b'n', b'e', b'.', 0xff,
        ]));

        assert!(
            matches!(
                BlendProject::check_save_filepath(filepath),
                Err(BlError::ValueError(message))
                    if message == "Invalid file extension (expected: 'blend', actual: '�')"
            ),
            "non-utf8 filepath extension must be rejected"
        );
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
    fn live_empty_open_epoch_and_stale_project() -> Result<()> {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py)?;
            let first = BlendProject::empty(&session)?;
            let directory = tempfile::tempdir()?;
            let saved = directory.path().join("epoch-source.blend");
            first.save(&saved)?;

            let second = BlendProject::open(&session, &saved)?;
            let stale_save = directory.path().join("stale.blend");
            assert!(
                matches!(first.save(&stale_save), Err(BlError::StaleDocument { .. })),
                "project from replaced document must not save"
            );

            let current_save = directory.path().join("epoch-current.blend");
            second.save(&current_save)?;
            assert!(
                current_save.is_file(),
                "current project save must create the blend file"
            );

            let invalid_blend = directory.path().join("invalid.blend");
            fs::write(&invalid_blend, b"not a Blender file")?;
            assert!(
                BlendProject::open(&session, &invalid_blend).is_err(),
                "invalid blend file must fail to open"
            );
            assert!(
                matches!(
                    second.save(&current_save),
                    Err(BlError::StaleDocument { .. })
                ),
                "failed document replacement must stale the previous project"
            );

            let recovered = BlendProject::attach_current(&session)?;
            let recovered_save = directory.path().join("epoch-recovered.blend");
            recovered.save(&recovered_save)?;
            assert!(
                recovered_save.is_file(),
                "recovered project save must create the blend file"
            );
            Ok(())
        })
    }
}
