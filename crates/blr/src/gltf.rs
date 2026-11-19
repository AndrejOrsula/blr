//! Focused GLB presets and owned observations around Blender's existing glTF operators.

use crate::domain::OperatorValue;
use crate::enums::{GltfAnimationMode, GltfFormat, GltfMaterialMode};
use crate::error::BlError;
use crate::export::{BlendExport, ExportRequest, GltfExporter};
use crate::import::{BlendImport, GltfImporter};
use crate::result::Result;
use crate::runtime::{BlenderOperatorExecutor, SessionAccess};
use crate::utils::python_helpers;
use pyo3::types::PyAnyMethods;
use pyo3::{Bound, PyAny, Python};
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::error::Error as StdError;
use std::fmt::{Debug, Display, Formatter};
use std::fs::File;
use std::hash::Hasher;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::{fmt, fs, result};

/// Reviewed configurations for common self-contained GLB workflows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GlbPreset {
    /// Selected static objects, with UVs, normals, and materials.
    StaticMeshInterchange,
    /// The active scene, with sampled scene animation.
    AnimatedScene,
}

impl GlbPreset {
    /// Builds the exporter options reviewed for this workflow.
    #[must_use]
    pub fn exporter(self) -> GltfExporter {
        let common = GltfExporter {
            export_format: GltfFormat::Glb,
            export_texcoords: true,
            export_normals: true,
            export_materials: GltfMaterialMode::Export,
            export_draco_mesh_compression_enable: false,
            export_yup: true,
            // Blender's apply path drops shape keys in the pinned version.
            export_apply: false,
            use_active_collection_with_nested: false,
            use_active_collection: false,
            ..GltfExporter::default()
        };
        match self {
            Self::StaticMeshInterchange => GltfExporter {
                use_selection: true,
                export_animations: false,
                ..common
            },
            Self::AnimatedScene => GltfExporter {
                use_selection: false,
                use_active_scene: true,
                export_animations: true,
                export_frame_range: true,
                export_force_sampling: true,
                export_animation_mode: GltfAnimationMode::Scene,
                ..common
            },
        }
    }
}

/// Owned description of an object observed in Blender.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbObjectDescription {
    /// Blender object name at observation time.
    pub name: String,
    /// Blender object type token.
    pub object_type: String,
    /// Datablock name, when the object has one.
    pub data_name: Option<String>,
    /// World matrix copied row by row.
    pub matrix_world: Vec<Vec<f64>>,
}

impl GlbObjectDescription {
    /// Returns the observed world matrix as four fixed-size rows.
    ///
    /// This validates only the matrix shape; values such as NaN and infinity are preserved.
    /// Copying a valid matrix does not allocate.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the matrix does not contain exactly four rows of four
    /// columns each.
    pub fn matrix_world_rows(&self) -> Result<[[f64; 4]; 4]> {
        if self.matrix_world.len() != 4 {
            return Err(BlError::ValueError(format!(
                "GLB object '{}' world matrix has {} rows; expected 4",
                self.name,
                self.matrix_world.len()
            )));
        }

        let mut rows = [[0.0; 4]; 4];
        for (row_index, (source, destination)) in
            self.matrix_world.iter().zip(rows.iter_mut()).enumerate()
        {
            if source.len() != 4 {
                return Err(BlError::ValueError(format!(
                    "GLB object '{}' world matrix row {row_index} has {} columns; expected 4",
                    self.name,
                    source.len()
                )));
            }
            destination.copy_from_slice(source);
        }

        Ok(rows)
    }
}

/// Metadata observed after Blender returned from a GLB export.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlbFileObservation {
    /// Actual normalized output path.
    pub path: PathBuf,
    /// File byte length, matching the declared GLB container length.
    pub byte_length: u64,
    /// GLB container version from its fixed header.
    pub version: u32,
}

/// Results observed around an export dispatch.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbExportReport {
    /// Effective wire-neutral exporter options, in operator argument order.
    pub effective_options: Vec<(String, String)>,
    /// Normalized path Blender was asked to write.
    pub path: PathBuf,
    /// Scene unit scale observed before dispatch.
    pub scene_unit_scale: f64,
    /// Coordinate policy documented for Blender's glTF exporter.
    pub coordinate_policy: String,
    /// Selected objects observed before dispatch; candidates are not proof of serialization.
    pub selected_candidates: Vec<GlbObjectDescription>,
    /// Final selected objects observed after dispatch, if observation succeeded.
    pub final_selection: Option<Vec<GlbObjectDescription>>,
    /// Output file observation, if the file passed fixed-header validation.
    pub output_file: Option<GlbFileObservation>,
    /// Whether any destination entry existed after dispatch, including an invalid partial file.
    pub output_path_exists: Option<bool>,
}

/// Results observed around an import dispatch.
#[derive(Clone, Debug, PartialEq)]
pub struct GlbImportReport {
    /// Effective wire-neutral importer options, in operator argument order.
    pub effective_options: Vec<(String, String)>,
    /// Canonical source path passed to Blender.
    pub path: PathBuf,
    /// Scene unit scale observed before dispatch.
    pub scene_unit_scale_before: f64,
    /// Scene unit scale observed after dispatch.
    pub scene_unit_scale_after: Option<f64>,
    /// Coordinate policy documented for Blender's glTF importer.
    pub coordinate_policy: String,
    /// Newly created objects, identified by RNA pointer and session UID during the operation.
    pub created_objects: Option<Vec<GlbObjectDescription>>,
    /// Selection observed after import, if observation succeeded.
    pub final_selection: Option<Vec<GlbObjectDescription>>,
}

/// Phase where the primary GLB conversion failure occurred.
///
/// `Operation` means the attempted operator execution path returned an error; it does not prove
/// that Blender dispatched the operator. `Observation` means dispatch returned success but a
/// post-operation observation failed. No stage establishes whether retrying is safe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GlbConversionStage {
    /// Input validation or observations required before attempting the operator.
    Preflight,
    /// The attempted operator execution path returned an error.
    Operation,
    /// Dispatch succeeded, but one or more post-operation observations failed.
    Observation,
    /// Conversion succeeded, but the enclosing document check failed afterward.
    DocumentValidation,
}

/// Conversion error retaining its primary phase, Blender error and partial observations.
#[must_use]
#[derive(Debug)]
pub struct GlbConversionError<R> {
    /// Stage of the primary failure. This does not certify retry safety.
    pub stage: GlbConversionStage,
    /// Original cause of the primary failure at `stage`.
    pub source: BlError,
    /// Partial report when the observations needed to build it succeeded.
    pub report: Option<Box<R>>,
    /// Observation failures, retained separately from the primary error.
    pub observation_errors: Vec<BlError>,
}

impl<R> Display for GlbConversionError<R> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.source)?;
        if !self.observation_errors.is_empty() {
            write!(
                f,
                " ({} observation error(s))",
                self.observation_errors.len()
            )?;
        }
        Ok(())
    }
}

impl<R: Debug + 'static> StdError for GlbConversionError<R> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.source)
    }
}

const GLB_MAGIC: &[u8; 4] = b"glTF";
#[cfg(test)]
const MINIMAL_GLB: &[u8] = b"glTF\x02\0\0\0\x18\0\0\0\x04\0\0\0JSON{}  ";
const YUP_POLICY: &str = "right-handed glTF Y-up; Blender (x, y, z) maps to (x, z, -y); export ignores scene scale_length";
const IMPORT_POLICY: &str = "right-handed glTF Y-up; Blender applies the inverse axis mapping and scene scale_length to glTF metres";

fn error<R>(stage: GlbConversionStage, source: BlError) -> GlbConversionError<R> {
    GlbConversionError {
        stage,
        source,
        report: None,
        observation_errors: Vec::new(),
    }
}

pub(crate) fn preflight_error<R>(source: BlError) -> GlbConversionError<R> {
    error(GlbConversionStage::Preflight, source)
}

pub(crate) fn check_document_after<R>(
    result: result::Result<R, GlbConversionError<R>>,
    check: Result<()>,
) -> result::Result<R, GlbConversionError<R>> {
    if let Err(source) = check {
        return match result {
            Ok(report) => Err(GlbConversionError {
                stage: GlbConversionStage::DocumentValidation,
                source,
                report: Some(Box::new(report)),
                observation_errors: Vec::new(),
            }),
            Err(mut failure) => {
                let already_reported = matches!(
                    (&failure.source, &source),
                    (
                        BlError::StaleDocument {
                            expected_epoch: left_expected,
                            actual_epoch: left_actual,
                        },
                        BlError::StaleDocument {
                            expected_epoch: right_expected,
                            actual_epoch: right_actual,
                        }
                    ) if left_expected == right_expected && left_actual == right_actual
                ) || failure.observation_errors.iter().any(|observation| {
                    matches!(
                        (observation, &source),
                        (
                            BlError::StaleDocument {
                                expected_epoch: left_expected,
                                actual_epoch: left_actual,
                            },
                            BlError::StaleDocument {
                                expected_epoch: right_expected,
                                actual_epoch: right_actual,
                            }
                        ) if left_expected == right_expected && left_actual == right_actual
                    )
                });
                if !already_reported {
                    failure.observation_errors.push(source);
                }
                Err(failure)
            }
        };
    }
    result
}

fn import_epoch_failure(
    dispatch: Result<()>,
    epoch_check: Result<()>,
    report: GlbImportReport,
) -> result::Result<(Result<()>, GlbImportReport), GlbConversionError<GlbImportReport>> {
    let Err(source) = epoch_check else {
        return Ok((dispatch, report));
    };
    Err(match dispatch {
        Ok(()) => GlbConversionError {
            stage: GlbConversionStage::DocumentValidation,
            source,
            report: Some(Box::new(report)),
            observation_errors: Vec::new(),
        },
        Err(dispatch_error) => GlbConversionError {
            stage: GlbConversionStage::Operation,
            source: dispatch_error,
            report: Some(Box::new(report)),
            observation_errors: vec![source],
        },
    })
}

fn options<E: BlendExport>(exporter: &E) -> Vec<(String, String)> {
    exporter
        .operator_arguments()
        .iter()
        .map(|(name, value)| (name.to_owned(), operator_value(value)))
        .collect()
}

fn import_options<E: BlendImport>(importer: &E) -> Vec<(String, String)> {
    importer
        .operator_arguments()
        .iter()
        .map(|(name, value)| (name.to_owned(), operator_value(value)))
        .collect()
}

fn operator_value(value: &OperatorValue) -> String {
    match value {
        OperatorValue::Bool(value) => value.to_string(),
        OperatorValue::Signed(value) => value.to_string(),
        OperatorValue::Unsigned(value) => value.to_string(),
        OperatorValue::Float(value) => value.to_string(),
        OperatorValue::String(value) => value.clone(),
        OperatorValue::StringSet(value) => {
            let mut values: Vec<_> = value.iter().cloned().collect();
            values.sort();
            values.join(",")
        }
        OperatorValue::Path(value) => value.display().to_string(),
    }
}

fn observe_scene_scale(py: Python<'_>) -> Result<f64> {
    Ok(py
        .import("bpy")?
        .getattr("context")?
        .getattr("scene")?
        .getattr("unit_settings")?
        .getattr("scale_length")?
        .extract()?)
}

fn object_description(object: &Bound<'_, PyAny>) -> Result<GlbObjectDescription> {
    let name = object.getattr("name")?.extract()?;
    let object_type = object.getattr("type")?.extract()?;
    let data = object.getattr("data")?;
    let data_name = if data.is_none() {
        None
    } else {
        Some(data.getattr("name")?.extract()?)
    };
    let matrix_world = object.getattr("matrix_world")?.extract()?;
    Ok(GlbObjectDescription {
        name,
        object_type,
        data_name,
        matrix_world,
    })
}

fn observe_selection(py: Python<'_>) -> Result<Vec<GlbObjectDescription>> {
    let selected = py
        .import("bpy")?
        .getattr("context")?
        .getattr("selected_objects")?;
    selected
        .try_iter()?
        .map(|object| object_description(&object?))
        .collect()
}

fn observe_file(path: &Path) -> Result<GlbFileObservation> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(BlError::ValueError(format!(
            "GLB output is not a regular file: '{}'",
            path.display()
        )));
    }
    if metadata.len() < 12 {
        return Err(BlError::ValueError(format!(
            "GLB output is shorter than its 12-byte header: '{}'",
            path.display()
        )));
    }
    let mut header = [0_u8; 12];
    File::open(path)?.read_exact(&mut header)?;
    let magic: [u8; 4] = header[..4].try_into().expect("fixed GLB header slice");
    let version = u32::from_le_bytes(header[4..8].try_into().expect("fixed GLB header slice"));
    let declared_length =
        u32::from_le_bytes(header[8..12].try_into().expect("fixed GLB header slice"));
    if &magic != GLB_MAGIC || version != 2 || u64::from(declared_length) != metadata.len() {
        return Err(BlError::ValueError(format!(
            "GLB output has invalid header (magic {:?}, version {version}, declared length {declared_length}, file length {})",
            magic,
            metadata.len()
        )));
    }
    Ok(GlbFileObservation {
        path: path.to_path_buf(),
        byte_length: metadata.len(),
        version,
    })
}

/// Length and content hash of an import source, compared before and after dispatch so a
/// replacement that is still in place when the import returns is reported. The hash only detects
/// change within this call; it is not a cryptographic digest.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SourceFingerprint {
    length: u64,
    hash: u64,
}

fn source_fingerprint(path: &Path) -> Result<SourceFingerprint> {
    let mut file = File::open(path)?;
    let mut hasher = DefaultHasher::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut length = 0_u64;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.write(&buffer[..count]);
        length = length.saturating_add(count as u64);
    }
    Ok(SourceFingerprint {
        length,
        hash: hasher.finish(),
    })
}

/// Re-reads an import source after dispatch; a changed or unreadable file is an observation
/// error.
fn observe_source_unchanged(path: &Path, before: SourceFingerprint) -> Result<()> {
    if source_fingerprint(path)? == before {
        return Ok(());
    }
    Err(BlError::ValueError(format!(
        "GLB import source changed during dispatch: '{}'",
        path.display()
    )))
}

fn validate_export<E: BlendExport>(exporter: &E, filepath: &Path) -> Result<PathBuf> {
    // `operator_request` validates the exporter before checking the path.
    let ExportRequest {
        filepath: path,
        request,
    } = exporter.operator_request(filepath)?;
    let format = request.arguments().get("export_format").map(operator_value);
    if format.as_deref() != Some("GLB") {
        return Err(BlError::ValueError(
            "observed GLB export requires export_format=GLB".into(),
        ));
    }
    let exporter = request.arguments();
    if exporter
        .get("export_keep_originals")
        .is_some_and(|value| matches!(value, OperatorValue::Bool(true)))
    {
        return Err(BlError::ValueError(
            "observed GLB export does not support keeping original external image files".into(),
        ));
    }
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            return Err(BlError::ValueError(format!(
                "GLB output already exists: '{}'",
                path.display()
            )));
        }
        Err(failure) if failure.kind() == ErrorKind::NotFound => {}
        Err(failure) => return Err(failure.into()),
    }
    Ok(path)
}

/// Exports one observed GLB through the established Blender operator seam.
pub(crate) fn export_glb_observed(
    access: SessionAccess<'_, '_>,
    exporter: &GltfExporter,
    filepath: impl AsRef<Path>,
) -> result::Result<GlbExportReport, GlbConversionError<GlbExportReport>> {
    export_glb_observed_with_dispatch(
        access.checked_python().map_err(preflight_error)?,
        exporter,
        filepath.as_ref(),
        |exporter, path| exporter.export(access, path),
        || access.ensure_live(),
    )
}

fn export_glb_observed_with_dispatch(
    py: Python<'_>,
    exporter: &GltfExporter,
    filepath: &Path,
    dispatch: impl FnOnce(&GltfExporter, &Path) -> Result<PathBuf>,
    ensure_live: impl FnOnce() -> Result<()>,
) -> result::Result<GlbExportReport, GlbConversionError<GlbExportReport>> {
    let path = validate_export(exporter, filepath)
        .map_err(|source| error(GlbConversionStage::Preflight, source))?;
    let effective_options = options(exporter);
    let scene_unit_scale =
        observe_scene_scale(py).map_err(|source| error(GlbConversionStage::Preflight, source))?;
    let selected_candidates =
        observe_selection(py).map_err(|source| error(GlbConversionStage::Preflight, source))?;
    let mut report = GlbExportReport {
        effective_options,
        path: path.clone(),
        scene_unit_scale,
        coordinate_policy: YUP_POLICY.into(),
        selected_candidates,
        final_selection: None,
        output_file: None,
        output_path_exists: None,
    };
    let dispatch = dispatch(exporter, &path);
    let liveness = ensure_live();
    if let Err(liveness_error) = liveness {
        let (stage, source) = match dispatch {
            Err(source) => (GlbConversionStage::Operation, source),
            Ok(_) => (
                GlbConversionStage::Observation,
                BlError::ValueError(format!(
                    "GLB export completed but runtime continuation check failed: {liveness_error}"
                )),
            ),
        };
        return Err(GlbConversionError {
            stage,
            source,
            report: Some(Box::new(report)),
            observation_errors: vec![liveness_error],
        });
    }
    if let Err(source) = dispatch {
        let mut observation_errors = Vec::new();
        match observe_selection(py) {
            Ok(selection) => report.final_selection = Some(selection),
            Err(observation) => observation_errors.push(observation),
        }
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                report.output_path_exists = Some(true);
                match observe_file(&path) {
                    Ok(file) => report.output_file = Some(file),
                    Err(observation) => observation_errors.push(observation),
                }
            }
            Err(failure) if failure.kind() == ErrorKind::NotFound => {
                report.output_path_exists = Some(false);
            }
            Err(failure) => observation_errors.push(failure.into()),
        }
        return Err(GlbConversionError {
            stage: GlbConversionStage::Operation,
            source,
            report: Some(Box::new(report)),
            observation_errors,
        });
    }
    let mut observation_errors = Vec::new();
    match observe_selection(py) {
        Ok(selection) => report.final_selection = Some(selection),
        Err(observation) => observation_errors.push(observation),
    }
    match observe_file(&path) {
        Ok(file) => {
            report.output_path_exists = Some(true);
            report.output_file = Some(file);
        }
        Err(observation) => {
            match fs::symlink_metadata(&path) {
                Ok(_) => report.output_path_exists = Some(true),
                Err(failure) if failure.kind() == ErrorKind::NotFound => {
                    report.output_path_exists = Some(false);
                }
                Err(failure) => observation_errors.push(failure.into()),
            }
            observation_errors.push(observation);
        }
    }
    if let Some(source) = observation_errors.first() {
        return Err(GlbConversionError {
            stage: GlbConversionStage::Observation,
            source: BlError::ValueError(format!(
                "GLB export completed but observations failed: {source}"
            )),
            report: Some(Box::new(report)),
            observation_errors,
        });
    }
    Ok(report)
}

fn validate_import_path(filepath: &Path) -> Result<PathBuf> {
    if filepath.as_os_str().is_empty() || !filepath.is_file() {
        return Err(BlError::ValueError(format!(
            "GLB import path is not a regular file: '{}'",
            filepath.display()
        )));
    }
    if filepath
        .extension()
        .is_some_and(|extension| !extension.eq_ignore_ascii_case("glb"))
    {
        return Err(BlError::ValueError(format!(
            "observed GLB import accepts only .glb files: '{}'",
            filepath.display()
        )));
    }
    observe_file(filepath)?;
    fs::canonicalize(filepath).map_err(Into::into)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct ObjectIdentity {
    pointer: usize,
    session_uid: i64,
}

fn identity(object: &Bound<'_, PyAny>) -> Result<ObjectIdentity> {
    Ok(ObjectIdentity {
        pointer: python_helpers::rna_pointer(object)?,
        session_uid: object.getattr("session_uid")?.extract()?,
    })
}

/// Fills an import report's post-dispatch fields and returns every failed observation, including
/// a source file that changed or became unreadable during the import.
fn observe_import_outcome(
    py: Python<'_>,
    before: &[(ObjectIdentity, GlbObjectDescription)],
    source: (&Path, SourceFingerprint),
    report: &mut GlbImportReport,
) -> Vec<BlError> {
    let mut observation_errors = Vec::new();
    match observe_scene_scale(py) {
        Ok(scale) => report.scene_unit_scale_after = Some(scale),
        Err(observation) => observation_errors.push(observation),
    }
    match observe_objects(py) {
        Ok(after) => report.created_objects = Some(newly_observed_objects(before, after)),
        Err(observation) => observation_errors.push(observation),
    }
    match observe_selection(py) {
        Ok(selection) => report.final_selection = Some(selection),
        Err(observation) => observation_errors.push(observation),
    }
    if let Err(observation) = observe_source_unchanged(source.0, source.1) {
        observation_errors.push(observation);
    }
    observation_errors
}

fn newly_observed_objects(
    before: &[(ObjectIdentity, GlbObjectDescription)],
    after: Vec<(ObjectIdentity, GlbObjectDescription)>,
) -> Vec<GlbObjectDescription> {
    let before_ids: HashSet<_> = before.iter().map(|(identity, _)| *identity).collect();
    after
        .into_iter()
        .filter(|(identity, _)| !before_ids.contains(identity))
        .map(|(_, description)| description)
        .collect()
}

fn observe_objects(py: Python<'_>) -> Result<Vec<(ObjectIdentity, GlbObjectDescription)>> {
    let objects = py.import("bpy")?.getattr("data")?.getattr("objects")?;
    objects
        .try_iter()?
        .map(|object| {
            let object = object?;
            Ok((identity(&object)?, object_description(&object)?))
        })
        .collect()
}

/// Imports one GLB and reports exact newly created object identities as owned descriptions.
pub(crate) fn import_glb_observed(
    access: SessionAccess<'_, '_>,
    importer: &GltfImporter,
    filepath: impl AsRef<Path>,
) -> result::Result<GlbImportReport, GlbConversionError<GlbImportReport>> {
    let path = validate_import_path(filepath.as_ref())
        .map_err(|source| error(GlbConversionStage::Preflight, source))?;
    importer
        .validate()
        .map_err(|source| error(GlbConversionStage::Preflight, source))?;
    let source_before =
        source_fingerprint(&path).map_err(|source| error(GlbConversionStage::Preflight, source))?;
    let effective_options = import_options(importer);
    let py = access.checked_python().map_err(preflight_error)?;
    let expected_epoch = access.temp_override_epoch().map_err(preflight_error)?;
    let scene_unit_scale_before =
        observe_scene_scale(py).map_err(|source| error(GlbConversionStage::Preflight, source))?;
    let before =
        observe_objects(py).map_err(|source| error(GlbConversionStage::Preflight, source))?;
    let report = GlbImportReport {
        effective_options,
        path: path.clone(),
        scene_unit_scale_before,
        scene_unit_scale_after: None,
        coordinate_policy: IMPORT_POLICY.into(),
        created_objects: None,
        final_selection: None,
    };
    let mut executor = BlenderOperatorExecutor::new(access);
    let dispatch = importer.import_with(&mut executor, &path);
    let liveness = access.ensure_live();
    if let Err(liveness_error) = liveness {
        let (stage, source) = match dispatch {
            Err(source) => (GlbConversionStage::Operation, source),
            Ok(()) => (
                GlbConversionStage::Observation,
                BlError::ValueError(format!(
                    "GLB import completed but runtime continuation check failed: {liveness_error}"
                )),
            ),
        };
        return Err(GlbConversionError {
            stage,
            source,
            report: Some(Box::new(report)),
            observation_errors: vec![liveness_error],
        });
    }
    let (dispatch, mut report) = import_epoch_failure(
        dispatch,
        access.ensure_document_epoch(expected_epoch),
        report,
    )?;
    let observation_errors =
        observe_import_outcome(py, &before, (&path, source_before), &mut report);
    if let Err(source) = dispatch {
        return Err(GlbConversionError {
            stage: GlbConversionStage::Operation,
            source,
            report: Some(Box::new(report)),
            observation_errors,
        });
    }
    if let Some(source) = observation_errors.first() {
        return Err(GlbConversionError {
            stage: GlbConversionStage::Observation,
            source: BlError::ValueError(format!(
                "GLB import completed but observations failed: {source}"
            )),
            report: Some(Box::new(report)),
            observation_errors,
        });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_tracing;
    use pyo3::types::{PyDict, PyDictMethods};
    use pyo3::{Py, PyResult};

    struct BpyModuleGuard {
        modules: Py<PyDict>,
        previous: Option<Py<PyAny>>,
    }

    impl BpyModuleGuard {
        fn install(py: Python<'_>) -> PyResult<Self> {
            let modules_object = py.import("sys")?.getattr("modules")?;
            let modules = modules_object.cast::<PyDict>()?;
            let previous = modules.get_item("bpy")?.map(Bound::unbind);
            let guard = Self {
                modules: modules.clone().unbind(),
                previous,
            };
            py.run(
                c"import sys, types\nbpy = types.ModuleType('bpy')\nbpy.context = types.SimpleNamespace(scene=types.SimpleNamespace(unit_settings=types.SimpleNamespace(scale_length=1.0)), selected_objects=[])\nsys.modules['bpy'] = bpy\n",
                None,
                None,
            )?;
            Ok(guard)
        }
    }

    impl Drop for BpyModuleGuard {
        fn drop(&mut self) {
            Python::attach(|py| match self.previous.take() {
                Some(previous) => self
                    .modules
                    .bind(py)
                    .set_item("bpy", previous)
                    .expect("restore previous bpy test module"),
                None => self
                    .modules
                    .bind(py)
                    .del_item("bpy")
                    .expect("remove temporary bpy test module"),
            });
        }
    }

    #[test]
    fn static_preset_sets_reviewed_glb_fields() {
        let exporter = GlbPreset::StaticMeshInterchange.exporter();
        assert_eq!(
            exporter.export_format,
            GltfFormat::Glb,
            "static preset uses glb format"
        );
        assert!(exporter.use_selection, "static preset exports selection");
        assert!(
            !exporter.use_active_scene,
            "static preset excludes active scene"
        );
        assert!(
            !exporter.export_animations,
            "static preset disables animation export"
        );
        assert!(
            exporter.export_texcoords,
            "static preset exports texture coordinates"
        );
        assert!(exporter.export_normals, "static preset exports normals");
        assert_eq!(
            exporter.export_materials,
            GltfMaterialMode::Export,
            "static preset exports materials"
        );
        assert!(
            !exporter.export_draco_mesh_compression_enable,
            "static preset disables draco compression"
        );
        assert!(exporter.export_yup, "static preset uses yup coordinates");
        assert!(!exporter.export_apply, "static preset preserves shape keys");
        assert!(
            !exporter.use_active_collection_with_nested,
            "static preset excludes nested active collection"
        );
        assert!(
            !exporter.use_active_collection,
            "static preset excludes active collection"
        );
    }

    #[test]
    fn animated_preset_sets_reviewed_scene_sampling_fields() {
        let exporter = GlbPreset::AnimatedScene.exporter();
        assert_eq!(
            exporter.export_format,
            GltfFormat::Glb,
            "animated preset uses glb format"
        );
        assert!(
            !exporter.use_selection,
            "animated preset excludes selection filter"
        );
        assert!(
            exporter.use_active_scene,
            "animated preset exports active scene"
        );
        assert!(
            exporter.export_animations,
            "animated preset exports animations"
        );
        assert!(
            exporter.export_frame_range,
            "animated preset exports frame range"
        );
        assert!(
            exporter.export_force_sampling,
            "animated preset forces animation sampling"
        );
        assert_eq!(
            exporter.export_animation_mode,
            GltfAnimationMode::Scene,
            "animated preset uses scene animation mode"
        );
        assert!(
            exporter.export_texcoords,
            "animated preset exports texture coordinates"
        );
        assert!(exporter.export_normals, "animated preset exports normals");
        assert_eq!(
            exporter.export_materials,
            GltfMaterialMode::Export,
            "animated preset exports materials"
        );
        assert!(
            !exporter.export_draco_mesh_compression_enable,
            "animated preset disables draco compression"
        );
        assert!(exporter.export_yup, "animated preset uses yup coordinates");
        assert!(
            !exporter.export_apply,
            "animated preset preserves shape keys"
        );
    }

    #[test]
    fn export_preflight_rejects_separate_format_and_external_originals() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("asset.glb");
        let separate = GltfExporter {
            export_format: GltfFormat::Separate,
            ..GltfExporter::default()
        };
        assert!(
            validate_export(&separate, &path).is_err(),
            "separate format fails glb preflight"
        );
        let external = GltfExporter {
            export_keep_originals: true,
            ..GltfExporter::default()
        };
        assert!(
            validate_export(&external, &path).is_err(),
            "external originals fail glb preflight"
        );
    }

    #[test]
    fn export_preflight_rejects_existing_files_and_dangling_symlinks() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let file = directory.path().join("existing.glb");
        fs::write(&file, []).expect("empty destination file");
        assert!(
            validate_export(&GltfExporter::default(), &file).is_err(),
            "existing output fails preflight"
        );

        #[cfg(unix)]
        {
            use std::os::unix;
            let link = directory.path().join("dangling.glb");
            unix::fs::symlink(directory.path().join("missing"), &link).expect("dangling symlink");
            assert!(
                validate_export(&GltfExporter::default(), &link).is_err(),
                "dangling output symlink fails preflight"
            );
        }
    }

    #[test]
    fn glb_header_observation_checks_magic_version_and_declared_length() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("valid.glb");
        fs::write(&path, MINIMAL_GLB).expect("minimal GLB container");
        let observation = observe_file(&path).expect("valid GLB header");
        assert_eq!(
            observation.version, 2,
            "observed glb header has version two"
        );
        assert_eq!(
            observation.byte_length, 24,
            "observed glb byte length matches fixture"
        );

        fs::write(&path, b"glTF\x01\0\0\0\x18\0\0\0\x04\0\0\0JSON{}  ")
            .expect("wrong version header");
        assert!(
            observe_file(&path).is_err(),
            "wrong glb version fails header observation"
        );
        fs::write(&path, b"glTF\x02\0\0\0\x19\0\0\0\x04\0\0\0JSON{}  ")
            .expect("wrong length header");
        assert!(
            observe_file(&path).is_err(),
            "wrong glb length fails header observation"
        );
    }

    #[test]
    fn import_preflight_accepts_glb_extension_or_magic_and_rejects_gltf() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let glb = directory.path().join("asset.glb");
        fs::write(&glb, MINIMAL_GLB).expect("minimal GLB");
        assert_eq!(
            validate_import_path(&glb).expect("valid minimal GLB path"),
            fs::canonicalize(&glb).expect("canonicalize minimal GLB path")
        );

        let extensionless = directory.path().join("asset");
        fs::write(&extensionless, MINIMAL_GLB).expect("extensionless GLB");
        assert_eq!(
            validate_import_path(&extensionless).expect("valid extensionless GLB path"),
            fs::canonicalize(&extensionless).expect("canonicalize extensionless GLB path")
        );

        let gltf = directory.path().join("asset.gltf");
        fs::write(&gltf, MINIMAL_GLB).expect("wrong extension");
        assert!(
            validate_import_path(&gltf).is_err(),
            "gltf extension fails glb import preflight"
        );
    }

    fn description(name: &str) -> GlbObjectDescription {
        GlbObjectDescription {
            name: name.to_owned(),
            object_type: "MESH".to_owned(),
            data_name: None,
            matrix_world: Vec::new(),
        }
    }

    fn empty_import_report() -> GlbImportReport {
        GlbImportReport {
            effective_options: Vec::new(),
            path: PathBuf::new(),
            scene_unit_scale_before: 1.0,
            scene_unit_scale_after: None,
            coordinate_policy: IMPORT_POLICY.into(),
            created_objects: None,
            final_selection: None,
        }
    }

    #[test]
    fn import_source_recheck_reports_changed_and_unreadable_files() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("source.glb");
        fs::write(&path, MINIMAL_GLB).expect("write source");
        let before = source_fingerprint(&path).expect("fingerprint source");
        observe_source_unchanged(&path, before).expect("an unchanged source passes");

        let mut same_length = MINIMAL_GLB.to_vec();
        *same_length.last_mut().expect("non-empty fixture") ^= 1;
        fs::write(&path, &same_length).expect("rewrite source in place");
        assert!(
            matches!(
                observe_source_unchanged(&path, before),
                Err(BlError::ValueError(message))
                    if message.contains("GLB import source changed during dispatch")
            ),
            "changed import source is reported"
        );

        fs::remove_file(&path).expect("remove source");
        assert!(
            observe_source_unchanged(&path, before).is_err(),
            "an unreadable source is an observation error"
        );
    }

    #[test]
    fn import_epoch_failure_matches_outer_document_reporting() {
        let stale = || BlError::StaleDocument {
            expected_epoch: 4,
            actual_epoch: Some(5),
        };
        let successful_dispatch = import_epoch_failure(Ok(()), Err(stale()), empty_import_report())
            .expect_err("successful import must report stale document");
        assert_eq!(
            successful_dispatch.stage,
            GlbConversionStage::DocumentValidation,
            "successful dispatch reports stale document validation"
        );
        assert!(
            matches!(successful_dispatch.source, BlError::StaleDocument { .. }),
            "successful dispatch retains stale document error"
        );
        assert!(
            successful_dispatch.observation_errors.is_empty(),
            "stale source is not duplicated as observation error"
        );
        assert!(
            successful_dispatch.report.is_some(),
            "successful dispatch report is retained"
        );

        let failed_dispatch = import_epoch_failure(
            Err(BlError::ValueError("operator failed".into())),
            Err(stale()),
            empty_import_report(),
        )
        .expect_err("dispatch error remains primary when document changes");
        assert_eq!(
            failed_dispatch.stage,
            GlbConversionStage::Operation,
            "dispatch error remains operation stage"
        );
        assert!(
            matches!(
                failed_dispatch.source,
                BlError::ValueError(message) if message == "operator failed"
            ),
            "dispatch failure remains primary error"
        );
        assert!(
            matches!(
                failed_dispatch.observation_errors.as_slice(),
                [BlError::StaleDocument {
                    expected_epoch: 4,
                    actual_epoch: Some(5)
                }]
            ),
            "stale document error is retained as observation error"
        );
        assert!(
            failed_dispatch.report.is_some(),
            "failed dispatch report is retained"
        );

        let deduplicated =
            check_document_after::<GlbImportReport>(Err(successful_dispatch), Err(stale()))
                .expect_err("outer check also detects the stale project");
        assert!(
            deduplicated.observation_errors.is_empty(),
            "outer stale check deduplicates the error"
        );
    }

    #[test]
    fn import_identity_uses_rna_pointer_and_session_uid_across_python_wrappers() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            py.run(
                c"class _BlrFakeObject:\n    def __init__(self, pointer, uid):\n        self.pointer = pointer\n        self.session_uid = uid\n    def as_pointer(self):\n        return self.pointer\nfirst = _BlrFakeObject(0x1234, 17)\nsecond = _BlrFakeObject(0x1234, 17)\nreused = _BlrFakeObject(0x1234, 18)\n",
                None,
                None,
            )
            .expect("install fake RNA wrappers");
            let first = identity(
                &py.eval(c"first", None, None)
                    .expect("evaluate first RNA wrapper"),
            )
            .expect("first stable identity");
            let second = identity(
                &py.eval(c"second", None, None)
                    .expect("evaluate second RNA wrapper"),
            )
            .expect("second stable identity");
            let reused = identity(
                &py.eval(c"reused", None, None)
                    .expect("evaluate reused pointer wrapper"),
            )
            .expect("reused pointer with a new UID");
            py.run(c"uid_reused = _BlrFakeObject(0x5678, 17)\n", None, None)
                .expect("create distinct RNA identity with a reused UID");
            let uid_reused = identity(
                &py.eval(c"uid_reused", None, None)
                    .expect("evaluate reused UID wrapper"),
            )
            .expect("reused UID with a new pointer");
            assert_eq!(
                first, second,
                "distinct Python wrappers represent one RNA value"
            );
            assert_ne!(first, reused, "a new session UID represents a new object");
            assert_ne!(
                first, uid_reused,
                "a reused session UID does not hide a new RNA value"
            );

            let before = vec![(first, description("sentinel"))];
            let after = vec![
                (second, description("same RNA, new wrapper")),
                (reused, description("reused pointer, new UID")),
                (uid_reused, description("reused UID, new pointer")),
            ];
            let created = newly_observed_objects(&before, after);
            assert_eq!(
                created.len(),
                2,
                "new identities produce two imported objects"
            );
            assert!(
                created
                    .iter()
                    .any(|object| object.name == "reused pointer, new UID"),
                "reused pointer with new uid is a created object"
            );
            assert!(
                created
                    .iter()
                    .any(|object| object.name == "reused UID, new pointer"),
                "reused uid with new pointer is a created object"
            );
        });
    }

    #[test]
    fn conversion_errors_expose_preflight_operation_observation_and_document_stages() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let _bpy = BpyModuleGuard::install(py).expect("minimal bpy fixture");
            let directory = tempfile::tempdir().expect("temporary directory");
            let path = directory.path().join("asset.glb");
            let invalid = GltfExporter {
                export_format: GltfFormat::Separate,
                ..GltfExporter::default()
            };
            let preflight = export_glb_observed_with_dispatch(
                py,
                &invalid,
                &path,
                |_, path| {
                    fs::write(path, MINIMAL_GLB).map_err(BlError::from)?;
                    Ok(path.to_path_buf())
                },
                || Ok(()),
            )
            .expect_err("invalid options fail before dispatch");
            assert_eq!(
                preflight.stage,
                GlbConversionStage::Preflight,
                "invalid options fail during preflight"
            );

            let operation = export_glb_observed_with_dispatch(
                py,
                &GltfExporter::default(),
                &path,
                |_, _| Err(BlError::ValueError("operator error".into())),
                || Ok(()),
            )
            .expect_err("operator execution path fails");
            assert_eq!(
                operation.stage,
                GlbConversionStage::Operation,
                "operator error is operation stage"
            );

            let observation = export_glb_observed_with_dispatch(
                py,
                &GltfExporter::default(),
                &path,
                |_, path| {
                    fs::write(path, MINIMAL_GLB).map_err(BlError::from)?;
                    py.run(
                        c"import bpy\nbpy.context.selected_objects = [object()]\n",
                        None,
                        None,
                    )?;
                    Ok(path.to_path_buf())
                },
                || Ok(()),
            )
            .expect_err("post-dispatch observation fails");
            assert_eq!(
                observation.stage,
                GlbConversionStage::Observation,
                "post-dispatch failure is observation stage"
            );

            let document = check_document_after::<GlbExportReport>(
                Ok(GlbExportReport {
                    effective_options: Vec::new(),
                    path: path.clone(),
                    scene_unit_scale: 1.0,
                    coordinate_policy: YUP_POLICY.into(),
                    selected_candidates: Vec::new(),
                    final_selection: None,
                    output_file: None,
                    output_path_exists: None,
                }),
                Err(BlError::ValueError("document changed".into())),
            )
            .expect_err("post-success document validation fails");
            assert_eq!(
                document.stage,
                GlbConversionStage::DocumentValidation,
                "post-success stale document is validation stage"
            );
            assert!(
                document.report.is_some(),
                "successful conversion report retained"
            );
        });
    }

    #[test]
    fn export_skips_observation_after_runtime_invalidation() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let _bpy = BpyModuleGuard::install(py).expect("minimal bpy fixture");
            let directory = tempfile::tempdir().expect("temporary directory");
            let path = directory.path().join("asset.glb");
            let failure = export_glb_observed_with_dispatch(
                py,
                &GltfExporter::default(),
                &path,
                |_, path| {
                    fs::write(path, MINIMAL_GLB).map_err(BlError::from)?;
                    Ok(path.to_path_buf())
                },
                || Err(BlError::DependencyError("runtime invalidated".into())),
            )
            .expect_err("invalidated continuation must stop observations");

            assert_eq!(failure.stage, GlbConversionStage::Observation);
            let report = failure.report.expect("partial report retained");
            assert!(
                report.final_selection.is_none(),
                "invalidated runtime skips selection observation"
            );
            assert!(
                report.output_file.is_none(),
                "invalidated runtime skips file observation"
            );
            assert_eq!(
                report.output_path_exists, None,
                "invalidated runtime skips existence observation"
            );
            assert!(
                matches!(
                    failure.observation_errors.as_slice(),
                    [BlError::DependencyError(message)] if message == "runtime invalidated"
                ),
                "runtime invalidation remains an observation error"
            );
            Ok::<_, BlError>(())
        })
        .expect("export invalidation fixture");
    }

    #[test]
    fn dispatched_errors_and_failed_observations_keep_truthful_partial_reports() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            let _bpy =
                BpyModuleGuard::install(py).expect("install minimal bpy observation fixture");
            let directory = tempfile::tempdir().expect("temporary directory");
            let partial_path = directory.path().join("partial.glb");
            let dispatched = export_glb_observed_with_dispatch(
                py,
                &GltfExporter::default(),
                &partial_path,
                |_, path| {
                    fs::write(path, b"partial").map_err(BlError::from)?;
                    Err(BlError::ValueError("scripted dispatch failure".into()))
                },
                || Ok(()),
            )
            .expect_err("scripted operator failure");
            assert!(
                matches!(
                    &dispatched.source,
                    BlError::ValueError(message) if message == "scripted dispatch failure"
                ),
                "scripted dispatch failure remains primary error"
            );
            assert_eq!(dispatched.stage, GlbConversionStage::Operation);
            let partial = dispatched.report.expect("partial observations retained");
            assert_eq!(partial.output_path_exists, Some(true));
            assert!(
                partial.output_file.is_none(),
                "invalid partial output fails file observation"
            );
            assert_eq!(
                partial
                    .final_selection
                    .as_ref()
                    .expect("final selection observation")
                    .len(),
                0
            );
            assert_eq!(dispatched.observation_errors.len(), 1);

            let observation_path = directory.path().join("observation.glb");
            let observation_failure = export_glb_observed_with_dispatch(
                py,
                &GltfExporter::default(),
                &observation_path,
                |_, path| {
                    fs::write(path, MINIMAL_GLB).map_err(BlError::from)?;
                    py.run(
                        c"import bpy\nbpy.context.selected_objects = [object()]\n",
                        None,
                        None,
                    )?;
                    Ok(path.to_path_buf())
                },
                || Ok(()),
            )
            .expect_err("final selection observation failure");
            assert!(
                matches!(
                    &observation_failure.source,
                    BlError::ValueError(message) if message.contains("observations failed")
                ),
                "failed post-dispatch observations report their error"
            );
            assert_eq!(observation_failure.stage, GlbConversionStage::Observation);
            let partial = observation_failure
                .report
                .expect("file observation remains in partial report");
            assert!(
                partial.output_file.is_some(),
                "valid file observation remains in partial report"
            );
            assert_eq!(partial.output_path_exists, Some(true));
            assert!(
                partial.final_selection.is_none(),
                "failed selection observation remains absent"
            );
            assert_eq!(observation_failure.observation_errors.len(), 1);
        });
    }
}
