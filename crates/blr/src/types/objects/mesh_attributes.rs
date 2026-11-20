//! Attribute-authoring ergonomics for the generated [`Mesh`] newtype.
//!
//! Blender meshes carry *named attributes* — per-vertex/-edge/-face/-corner data (floats,
//! integers, booleans, vectors, colors, UVs) that geometry-nodes and shaders read by name.
//! [`MeshAttributeExt`] lets callers create those attributes and bulk-write their values from
//! Rust slices, the authoring counterpart to the read access the generated
//! [`MeshMethods`](blr_sys::bpy::types::MeshMethods) accessors already provide.
//!
//! Creation goes through `mesh.attributes.new` / `mesh.color_attributes.new` / `mesh.uv_layers.new`
//! and values are written with `foreach_set` — a non-RNA Python method — so the whole module uses
//! raw pyo3 on the bound mesh (the idiom in [`crate::CollectionExt`]).
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{Attribute_data_type, Attribute_domain, Mesh, Object};
//!
//! fn main() -> blr::BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session.with_python(|access| {
//!         let _cube = Object::new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             PrimitiveUvs::Generate,
//!             [0.0; 3],
//!             [0.0; 3],
//!             [1.0; 3],
//!         )?;
//!         let mesh = Mesh::from_active(access)?;
//!         // Author a UV map and a per-corner color, then a generic per-face integer attribute.
//!         let n_loops = 24usize; // default cube: 6 quad faces x 4 corners
//!         mesh.set_uv_map(access, "UVMap", &vec![[0.0, 0.0]; n_loops])?;
//!         mesh.set_color_attribute(
//!             access,
//!             "Col",
//!             Attribute_domain::Corner,
//!             &vec![[1.0, 0.0, 0.0, 1.0]; n_loops],
//!         )?;
//!         let _ids = mesh.add_attribute(
//!             access,
//!             "face_id",
//!             Attribute_data_type::Int,
//!             Attribute_domain::Face,
//!         )?;
//!         mesh.remove_attribute(access, "face_id")?;
//!         Ok(())
//!     })?;
//!     Ok(())
//! }
//! ```
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Attribute, Attribute_data_type, Attribute_domain, Mesh};
use pyo3::intern;
use pyo3::prelude::{Bound, IntoPyObject, Py, PyAny, Python};
#[cfg(test)]
use pyo3::types::PyModule;
use pyo3::types::{PyAnyMethods, PyDict};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use crate::utils::transaction::{DispatchOutcome, RollbackRunner};
use crate::utils::{python_helpers, transaction};

/// Owned Blender attribute metadata. `len` counts domain elements, not scalar components.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MeshAttributeInfo {
    /// Exact Blender attribute name.
    pub name: String,
    /// Exact native storage type, including types unsupported by typed reads.
    pub data_type: Attribute_data_type,
    /// Exact native element domain.
    pub domain: Attribute_domain,
    /// Number of elements in the domain.
    pub len: usize,
    /// Blender's native internal-attribute marker.
    pub is_internal: bool,
}

/// Owned values for the typed attribute families supported by [`MeshAttributeExt::read_attribute`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MeshAttributeData {
    /// One 32-bit floating-point value per element.
    Float(Vec<f32>),
    /// One signed 32-bit integer per element.
    Int(Vec<i32>),
    /// One boolean value per element.
    Bool(Vec<bool>),
    /// Three 32-bit floating-point components per element.
    Vector(Vec<[f32; 3]>),
    /// Scene-linear RGBA values per element; byte storage is returned after native quantization.
    Color(Vec<[f32; 4]>),
    /// Two 32-bit floating-point components per element.
    Float2(Vec<[f32; 2]>),
}

/// Owned attribute metadata and values copied from Blender.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct MeshAttributeSnapshot {
    /// Owned metadata for the copied attribute.
    pub info: MeshAttributeInfo,
    /// Owned values copied from Blender.
    pub data: MeshAttributeData,
}

/// Blender stores attribute and UV floating-point components as 32-bit values. Accept the exact
/// stored value and the small tolerance used by the schema-facing float tests, while rejecting
/// non-finite values and silent normalization outside that tolerance.
const F32_READBACK_TOLERANCE: f32 = 1.0e-6;

#[derive(Clone, Copy)]
enum ForeachReadback<'buffer> {
    F32(&'buffer [f32]),
    I32(&'buffer [i32]),
    Bool(&'buffer [bool]),
}

/// Rejects non-finite components before a setter enters a transaction or accesses Blender. Blender
/// may partially commit a `foreach_set` before reporting an error, so this check is intentionally
/// performed on the caller-owned Rust slice first.
fn validate_finite_components(what: &str, values: impl IntoIterator<Item = f32>) -> Result<()> {
    for (index, value) in values.into_iter().enumerate() {
        if !value.is_finite() {
            return Err(BlError::ValueError(format!(
                "{what} component {index} must be finite, got {value}"
            )));
        }
    }
    Ok(())
}

/// Number of elements in `domain` for this mesh (`mesh.attributes.domain_size(domain)`), e.g.
/// vertices for `POINT`, loops for `CORNER`.
fn domain_size(mesh: &Mesh, py: Python<'_>, domain: Attribute_domain) -> Result<usize> {
    let size: i64 = mesh
        .bind(py)
        .getattr(intern!(py, "attributes"))?
        .call_method1(intern!(py, "domain_size"), (domain.as_py_name(),))?
        .extract()?;
    usize::try_from(size).map_err(|_| {
        BlError::ValueError(format!(
            "mesh attribute domain size for {} does not fit in usize: {size}",
            domain.as_py_name()
        ))
    })
}

fn mesh_read_mode_preflight(mesh: &Mesh, py: Python<'_>) -> Result<()> {
    let is_editmode: bool = mesh
        .bind(py)
        .getattr(intern!(py, "is_editmode"))?
        .extract()?;
    if is_editmode {
        return Err(BlError::ValueError(
            "mesh attribute reads are unavailable in Edit Mode".to_owned(),
        ));
    }
    Ok(())
}

fn owned_attribute_info(attribute: &Bound<'_, PyAny>, py: Python<'_>) -> Result<MeshAttributeInfo> {
    let name: String = attribute.getattr(intern!(py, "name"))?.extract()?;
    let data_type_name: String = attribute.getattr(intern!(py, "data_type"))?.extract()?;
    let domain_name: String = attribute.getattr(intern!(py, "domain"))?.extract()?;
    let data_type = Attribute_data_type::from_py_name(&data_type_name)?;
    let domain = Attribute_domain::from_py_name(&domain_name)?;
    let data = attribute.getattr(intern!(py, "data"))?;
    let raw_len: i64 = data.call_method0(intern!(py, "__len__"))?.extract()?;
    let len = usize::try_from(raw_len).map_err(|_| {
        BlError::ValueError(format!(
            "attribute {name:?} data length does not fit in usize: {raw_len}"
        ))
    })?;
    let is_internal: bool = attribute.getattr(intern!(py, "is_internal"))?.extract()?;
    Ok(MeshAttributeInfo {
        name,
        data_type,
        domain,
        len,
        is_internal,
    })
}

fn checked_component_len(info: &MeshAttributeInfo, components: usize) -> Result<usize> {
    info.len.checked_mul(components).ok_or_else(|| {
        BlError::ValueError(format!(
            "attribute {:?} component count overflows usize",
            info.name
        ))
    })
}

fn reserve_attribute_rows<const N: usize>(info: &MeshAttributeInfo) -> Result<Vec<[f32; N]>> {
    let mut rows = Vec::new();
    rows.try_reserve_exact(info.len).map_err(|_| {
        BlError::ValueError(format!(
            "unable to allocate {} decoded row(s) for attribute {:?}",
            info.len, info.name
        ))
    })?;
    Ok(rows)
}

fn checked_attribute_domain(mesh: &Mesh, py: Python<'_>, info: &MeshAttributeInfo) -> Result<()> {
    if !matches!(
        info.domain,
        Attribute_domain::Point
            | Attribute_domain::Edge
            | Attribute_domain::Face
            | Attribute_domain::Corner
    ) {
        return Err(BlError::ValueError(format!(
            "attribute {:?} domain {} is unsupported for typed mesh reads",
            info.name,
            info.domain.as_py_name()
        )));
    }
    let expected = domain_size(mesh, py, info.domain)?;
    if info.len != expected {
        return Err(BlError::ValueError(format!(
            "attribute {:?} has {} data item(s), expected {expected} for {} domain",
            info.name,
            info.len,
            info.domain.as_py_name()
        )));
    }
    Ok(())
}

fn float_rows<const N: usize>(info: &MeshAttributeInfo, flat: &[f32]) -> Result<Vec<[f32; N]>> {
    let expected = checked_component_len(info, N)?;
    validate_readback_len(&info.name, expected, flat.len())?;
    let mut rows = reserve_attribute_rows(info)?;
    rows.extend_from_slice(flat.as_chunks::<N>().0);
    validate_readback_len(&info.name, info.len, rows.len())?;
    Ok(rows)
}

fn read_attribute_data(
    mesh: &Mesh,
    py: Python<'_>,
    attribute: &Bound<'_, PyAny>,
    info: &MeshAttributeInfo,
) -> Result<MeshAttributeData> {
    checked_attribute_domain(mesh, py, info)?;
    let data = attribute.getattr(intern!(py, "data"))?;
    let (field, components) = match info.data_type {
        Attribute_data_type::Float | Attribute_data_type::Int | Attribute_data_type::Boolean => {
            ("value", 1)
        }
        Attribute_data_type::FloatVector => ("vector", 3),
        Attribute_data_type::FloatColor | Attribute_data_type::ByteColor => ("color", 4),
        Attribute_data_type::Float2 => ("vector", 2),
        _ => {
            return Err(BlError::ValueError(format!(
                "attribute {:?} storage type {} is unsupported for typed mesh reads",
                info.name,
                info.data_type.as_py_name()
            )));
        }
    };
    let expected = checked_component_len(info, components)?;
    match info.data_type {
        Attribute_data_type::Float => {
            let values = python_helpers::foreach_get_f32(&data, py, Some(field), expected)?;
            validate_readback_len(&info.name, expected, values.len())?;
            Ok(MeshAttributeData::Float(values))
        }
        Attribute_data_type::Int => {
            let values = foreach_get_i32(&data, py, field, info.len)?;
            Ok(MeshAttributeData::Int(values))
        }
        Attribute_data_type::Boolean => {
            let values = foreach_get_bool(&data, py, field, info.len)?;
            validate_readback_len(&info.name, info.len, values.len())?;
            Ok(MeshAttributeData::Bool(values))
        }
        Attribute_data_type::FloatVector => Ok(MeshAttributeData::Vector(float_rows::<3>(
            info,
            &python_helpers::foreach_get_f32(&data, py, Some(field), expected)?,
        )?)),
        Attribute_data_type::FloatColor | Attribute_data_type::ByteColor => {
            Ok(MeshAttributeData::Color(float_rows::<4>(
                info,
                &python_helpers::foreach_get_f32(&data, py, Some(field), expected)?,
            )?))
        }
        Attribute_data_type::Float2 => Ok(MeshAttributeData::Float2(float_rows::<2>(
            info,
            &python_helpers::foreach_get_f32(&data, py, Some(field), expected)?,
        )?)),
        _ => unreachable!("unsupported storage rejected above"),
    }
}

fn uv_layer_data<'py>(
    mesh: &Mesh,
    py: Python<'py>,
    name: &str,
) -> Result<Option<(MeshAttributeInfo, Bound<'py, PyAny>)>> {
    let uv_layers = mesh.bind(py).getattr(intern!(py, "uv_layers"))?;
    let layer = uv_layers.call_method1(intern!(py, "get"), (name,))?;
    if layer.is_none() {
        return Ok(None);
    }
    let attributes = mesh.bind(py).getattr(intern!(py, "attributes"))?;
    let attribute = attributes.call_method1(intern!(py, "get"), (name,))?;
    if attribute.is_none() {
        return Err(BlError::ValueError(format!(
            "UV layer {name:?} is missing its mesh attribute metadata"
        )));
    }
    let info = owned_attribute_info(&attribute, py)?;
    if info.data_type != Attribute_data_type::Float2 || info.domain != Attribute_domain::Corner {
        return Err(BlError::ValueError(format!(
            "UV layer {name:?} has unexpected storage/domain {}/{}",
            info.data_type.as_py_name(),
            info.domain.as_py_name()
        )));
    }
    Ok(Some((info, layer.getattr(intern!(py, "data"))?)))
}

/// Validates that `rows` (one value per domain element) equals `domain_size(domain)` before any
/// attribute is created or written, so a length mismatch leaves the mesh untouched. Returns
/// [`BlError::ValueError`] naming the expected vs. actual element and value counts (`components`
/// values per element). Call this *first* in every setter.
fn ensure_domain_len(
    mesh: &Mesh,
    py: Python<'_>,
    domain: Attribute_domain,
    rows: usize,
    components: usize,
) -> Result<()> {
    let n_elems = domain_size(mesh, py, domain)?;
    let expected_values = n_elems.checked_mul(components).ok_or_else(|| {
        BlError::ValueError(format!(
            "{} domain value count overflows usize",
            domain.as_py_name()
        ))
    })?;
    let actual_values = rows.checked_mul(components).ok_or_else(|| {
        BlError::ValueError(format!(
            "provided {} value count overflows usize",
            domain.as_py_name()
        ))
    })?;
    if rows != n_elems {
        return Err(BlError::ValueError(format!(
            "expected {n_elems} {} element(s) ({} value(s)), got {rows} ({} value(s))",
            domain.as_py_name(),
            expected_values,
            actual_values
        )));
    }
    Ok(())
}

/// Gets the attribute named `name` from `mesh.<group_attr>` if it exists (validating that its
/// `data_type`/`domain` match `data_type`/`domain`), otherwise creates it there. `group_attr` is
/// `"attributes"` or `"color_attributes"`. Returns [`BlError::ValueError`] when an existing
/// attribute of that name has a different type or domain (never clobbers).
fn upsert_in_group<'py>(
    mesh: &Mesh,
    py: Python<'py>,
    group_attr: &str,
    name: &str,
    data_type: Attribute_data_type,
    domain: Attribute_domain,
    runner: &mut RollbackRunner<'py>,
) -> Result<Attribute> {
    let group = mesh.bind(py).getattr(group_attr)?;
    let existing = group.call_method1(intern!(py, "get"), (name,))?;
    if existing.is_none() {
        // Keep the raw return value until its exact inverse is registered. Extracting the
        // generated `Attribute` wrapper is fallible, while the raw RNA handle is enough to
        // remove this specific attribute if extraction or a later write fails.
        let created = runner.non_restorable_dispatch(|| {
            mesh_geometry::fenced_outcome(|| {
                group.call_method1(
                    intern!(py, "new"),
                    (name, data_type.as_py_name(), domain.as_py_name()),
                )
            })
        })?;
        let rollback_attribute = created.clone().unbind();
        runner.register_rollback(move || {
            let result = mesh_geometry::fenced(|| {
                group.call_method1(intern!(py, "remove"), (rollback_attribute.bind(py),))
            });
            result?;
            Ok(())
        });
        Ok(runner.non_restorable_step(|| Ok(created.extract()?))?)
    } else {
        let got_type: String = existing.getattr(intern!(py, "data_type"))?.extract()?;
        let got_domain: String = existing.getattr(intern!(py, "domain"))?.extract()?;
        if got_type != data_type.as_py_name() || got_domain != domain.as_py_name() {
            return Err(BlError::ValueError(format!(
                "attribute {name:?} already exists as {got_type}/{got_domain}; \
                 cannot reuse it as {}/{}",
                data_type.as_py_name(),
                domain.as_py_name()
            )));
        }
        Ok(existing.extract()?)
    }
}

/// Blender's color-attribute collection supports only point and corner domains. Check this before
/// `attributes.new` so a rejected domain cannot leave a newly-created collection member.
fn ensure_color_domain(domain: Attribute_domain) -> Result<()> {
    if matches!(domain, Attribute_domain::Point | Attribute_domain::Corner) {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "color attributes require POINT or CORNER domain, got {}",
            domain.as_py_name()
        )))
    }
}

/// Reads an integer attribute component buffer through Blender's typed `foreach_get` API.
fn foreach_get_i32<'py>(
    data: &Bound<'py, PyAny>,
    py: Python<'py>,
    elem: &str,
    len: usize,
) -> Result<Vec<i32>> {
    let buffer = python_helpers::new_zeroed_i32_array(py, len)?;
    data.call_method1(intern!(py, "foreach_get"), (elem, &buffer))?;
    let values = python_helpers::array_to_i32_vec(&buffer)?;
    validate_readback_len(elem, len, values.len())?;
    Ok(values)
}

/// Reads a boolean component buffer through Blender's typed `foreach_get` API.
fn foreach_get_bool<'py>(
    data: &Bound<'py, PyAny>,
    py: Python<'py>,
    elem: &str,
    len: usize,
) -> Result<Vec<bool>> {
    // Byte-buffer plumbing, matching `foreach_get_f32`/`foreach_get_i32`: a Python list of `len`
    // integers costs one object per element in each direction. `b` items are single signed bytes,
    // so the raw buffer is already the value sequence.
    let buffer = python_helpers::new_zeroed_i8_array(py, len)?;
    data.call_method1(intern!(py, "foreach_get"), (elem, &buffer))?;
    let raw: Vec<u8> = buffer.call_method0(intern!(py, "tobytes"))?.extract()?;
    validate_readback_len(elem, len, raw.len())?;
    raw.into_iter()
        .map(|byte| i8::from_ne_bytes([byte]))
        .enumerate()
        .map(|(index, value)| match value {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(BlError::ValueError(format!(
                "{elem} boolean readback at index {index} returned {value}, expected 0 or 1"
            ))),
        })
        .collect()
}

fn validate_readback_len(elem: &str, expected: usize, actual: usize) -> Result<()> {
    if expected == actual {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "{elem} readback returned {actual} value(s), expected exactly {expected}"
        )))
    }
}

fn validate_f32_readback(elem: &str, expected: &[f32], actual: &[f32]) -> Result<()> {
    validate_readback_len(elem, expected.len(), actual.len())?;
    for (index, (&expected, &actual)) in expected.iter().zip(actual).enumerate() {
        #[expect(
            clippy::float_cmp,
            reason = "exact equality accepts the stored value before the tolerance check"
        )]
        let matches = expected.is_finite()
            && actual.is_finite()
            && (expected == actual || (expected - actual).abs() <= F32_READBACK_TOLERANCE);
        if !matches {
            return Err(BlError::ValueError(format!(
                "{elem} float readback mismatch at index {index}: expected {expected}, got {actual}"
            )));
        }
    }
    Ok(())
}

fn validate_i32_readback(elem: &str, expected: &[i32], actual: &[i32]) -> Result<()> {
    validate_readback_len(elem, expected.len(), actual.len())?;
    for (index, (&expected, &actual)) in expected.iter().zip(actual).enumerate() {
        if expected != actual {
            return Err(BlError::ValueError(format!(
                "{elem} integer readback mismatch at index {index}: expected {expected}, got {actual}"
            )));
        }
    }
    Ok(())
}

fn validate_bool_readback(elem: &str, expected: &[bool], actual: &[bool]) -> Result<()> {
    validate_readback_len(elem, expected.len(), actual.len())?;
    for (index, (&expected, &actual)) in expected.iter().zip(actual).enumerate() {
        if expected != actual {
            return Err(BlError::ValueError(format!(
                "{elem} boolean readback mismatch at index {index}: expected {expected}, got {actual}"
            )));
        }
    }
    Ok(())
}

fn collection_index_by_pointer(
    collection: &Bound<'_, PyAny>,
    expected_pointer: usize,
    what: &str,
) -> Result<usize> {
    for (index, item) in collection.try_iter()?.enumerate() {
        let item = item?;
        if python_helpers::rna_pointer(item.as_any())? == expected_pointer {
            return Ok(index);
        }
    }
    Err(BlError::ValueError(format!(
        "{what} is not present in its collection"
    )))
}

/// Writes `flat` into `attr.data` via the non-RNA `foreach_set(elem, flat)` Python method, then
/// reads the same typed component buffer back. A write or readback error is returned to the caller
/// so its surrounding [`RollbackRunner`] can classify it as a partial mutation and run any exact
/// inverse for a newly-created attribute.
fn write_foreach<'py, V>(
    attr: &Attribute,
    py: Python<'py>,
    elem: &str,
    flat: V,
    readback: ForeachReadback<'_>,
) -> DispatchOutcome<()>
where
    V: IntoPyObject<'py>,
{
    let data = match attr.bind(py).getattr(intern!(py, "data")) {
        Ok(data) => data,
        Err(error) => return DispatchOutcome::Blocked(error.into()),
    };
    write_foreach_data(&data, py, elem, flat, readback)
}

fn write_foreach_data<'py, V>(
    data: &Bound<'py, PyAny>,
    py: Python<'py>,
    elem: &str,
    flat: V,
    readback: ForeachReadback<'_>,
) -> DispatchOutcome<()>
where
    V: IntoPyObject<'py>,
{
    mesh_geometry::fenced_outcome(|| data.call_method1(intern!(py, "foreach_set"), (elem, flat)))
        .map_attempted(|result| {
            result?;
            match readback {
                ForeachReadback::F32(expected) => {
                    let actual =
                        python_helpers::foreach_get_f32(data, py, Some(elem), expected.len())?;
                    validate_f32_readback(elem, expected, &actual)
                }
                ForeachReadback::I32(expected) => {
                    let actual = foreach_get_i32(data, py, elem, expected.len())?;
                    validate_i32_readback(elem, expected, &actual)
                }
                ForeachReadback::Bool(expected) => {
                    let actual = foreach_get_bool(data, py, elem, expected.len())?;
                    validate_bool_readback(elem, expected, &actual)
                }
            }
        })
}

fn dispatch_after_preflight<T>(
    preflight: Result<T>,
    dispatch: impl FnOnce(T) -> DispatchOutcome<()>,
) -> DispatchOutcome<()> {
    match preflight {
        Ok(value) => dispatch(value),
        Err(error) => DispatchOutcome::Blocked(error),
    }
}

/// Combines every cleanup error in execution order instead of stopping at the first failed
/// restoration. The transaction runner preserves the returned diagnostic alongside the primary
/// mutation error.
fn combine_cleanup_errors(errors: Vec<BlError>) -> Option<BlError> {
    errors
        .into_iter()
        .reduce(|primary, cleanup| BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        })
}

struct UvLayerSnapshot {
    layer: Py<PyAny>,
    active: bool,
    active_render: bool,
}

struct UvStateSnapshot {
    layers: Vec<UvLayerSnapshot>,
    active: Option<Py<PyAny>>,
    active_index: i64,
    active_render: Option<Py<PyAny>>,
    active_render_index: i64,
}

fn optional_pointer(value: &Bound<'_, PyAny>) -> Result<Option<usize>> {
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(python_helpers::rna_pointer(value)?))
    }
}

/// Registers the snapshot restore before the optional created-layer inverse. Rollback runs actions
/// in reverse registration order, so a created UV layer is removed before prior active flags are
/// restored.
fn register_uv_restore<'a>(
    runner: &mut RollbackRunner<'a>,
    restore: impl FnOnce() -> Result<()> + 'a,
) {
    runner.register_rollback(restore);
}

fn register_uv_remove<'a>(
    runner: &mut RollbackRunner<'a>,
    remove: impl FnOnce() -> Result<()> + 'a,
) {
    runner.register_rollback(remove);
}

#[expect(
    clippy::too_many_lines,
    reason = "one restore-then-verify pass keeps every collected UV rollback diagnostic together"
)]
fn restore_uv_state(
    py: Python<'_>,
    uv_layers: &Bound<'_, PyAny>,
    previous: &UvStateSnapshot,
) -> Result<()> {
    let mut errors = Vec::new();
    for layer in &previous.layers {
        if let Err(error) = layer
            .layer
            .bind(py)
            .setattr(intern!(py, "active"), layer.active)
        {
            errors.push(error.into());
        }
        if let Err(error) = layer
            .layer
            .bind(py)
            .setattr(intern!(py, "active_render"), layer.active_render)
        {
            errors.push(error.into());
        }
    }

    // Restore exact collection selections after the per-layer flags. These handles are from the
    // pre-call collection and the created layer inverse has already run by this point.
    let restore_active = match &previous.active {
        Some(layer) => uv_layers.setattr(intern!(py, "active"), layer.bind(py)),
        None => uv_layers.setattr(intern!(py, "active"), py.None()),
    };
    if let Err(error) = restore_active {
        errors.push(error.into());
    }
    if let Err(error) = uv_layers.setattr(intern!(py, "active_index"), previous.active_index) {
        errors.push(error.into());
    }
    let restore_active_render = match &previous.active_render {
        Some(layer) => uv_layers.setattr(intern!(py, "active_render"), layer.bind(py)),
        None => uv_layers.setattr(intern!(py, "active_render"), py.None()),
    };
    if let Err(error) = restore_active_render {
        errors.push(error.into());
    }
    if let Err(error) = uv_layers.setattr(
        intern!(py, "active_render_index"),
        previous.active_render_index,
    ) {
        errors.push(error.into());
    }

    // Rollback itself is a fallible boundary. Verify the exact collection shape and identities so
    // a successful-looking cleanup cannot hide a foreign or stale active handle.
    let current_count = match uv_layers.len() {
        Ok(count) => Some(count),
        Err(error) => {
            errors.push(error.into());
            None
        }
    };
    if current_count != Some(previous.layers.len()) {
        errors.push(BlError::ValueError(format!(
            "UV rollback restored {} layer(s), expected {}",
            current_count.unwrap_or_default(),
            previous.layers.len()
        )));
    }
    let actual_active = match uv_layers.getattr(intern!(py, "active")) {
        Ok(value) => match optional_pointer(value.as_any()) {
            Ok(pointer) => pointer,
            Err(error) => {
                errors.push(error);
                None
            }
        },
        Err(error) => {
            errors.push(error.into());
            None
        }
    };
    let expected_active = match &previous.active {
        Some(layer) => match python_helpers::rna_pointer(layer.bind(py).as_any()) {
            Ok(pointer) => Some(pointer),
            Err(error) => {
                errors.push(error);
                None
            }
        },
        None => None,
    };
    if actual_active != expected_active {
        errors.push(BlError::ValueError(format!(
            "UV rollback restored active identity {actual_active:?}, expected {expected_active:?}"
        )));
    }
    let actual_active_render = match uv_layers.getattr(intern!(py, "active_render")) {
        Ok(value) => match optional_pointer(value.as_any()) {
            Ok(pointer) => pointer,
            Err(error) => {
                errors.push(error);
                None
            }
        },
        Err(error) => {
            errors.push(error.into());
            None
        }
    };
    let expected_active_render = match &previous.active_render {
        Some(layer) => match python_helpers::rna_pointer(layer.bind(py).as_any()) {
            Ok(pointer) => Some(pointer),
            Err(error) => {
                errors.push(error);
                None
            }
        },
        None => None,
    };
    if actual_active_render != expected_active_render {
        errors.push(BlError::ValueError(format!(
            "UV rollback restored render identity {actual_active_render:?}, expected {expected_active_render:?}"
        )));
    }
    let actual_active_render_index = match uv_layers.getattr(intern!(py, "active_render_index")) {
        Ok(value) => match value.extract::<i64>() {
            Ok(index) => Some(index),
            Err(error) => {
                errors.push(error.into());
                None
            }
        },
        Err(error) => {
            errors.push(error.into());
            None
        }
    };
    if actual_active_render_index != Some(previous.active_render_index) {
        errors.push(BlError::ValueError(format!(
            "UV rollback restored active render index {actual_active_render_index:?}, expected {}",
            previous.active_render_index
        )));
    }
    let actual_active_index = match uv_layers.getattr(intern!(py, "active_index")) {
        Ok(value) => match value.extract::<i64>() {
            Ok(index) => Some(index),
            Err(error) => {
                errors.push(error.into());
                None
            }
        },
        Err(error) => {
            errors.push(error.into());
            None
        }
    };
    if actual_active_index != Some(previous.active_index) {
        errors.push(BlError::ValueError(format!(
            "UV rollback restored active index {actual_active_index:?}, expected {}",
            previous.active_index
        )));
    }

    match uv_layers.try_iter() {
        Ok(iter) => {
            let mut current = Vec::new();
            for item in iter {
                match item {
                    Ok(layer) => current.push(layer),
                    Err(error) => errors.push(error.into()),
                }
            }
            for (index, expected) in previous.layers.iter().enumerate() {
                let Some(actual) = current.get(index) else {
                    break;
                };
                match python_helpers::rna_pointer(actual.as_any()) {
                    Ok(actual_pointer) => match python_helpers::rna_pointer(expected.layer.bind(py).as_any()) {
                        Ok(expected_pointer) if actual_pointer != expected_pointer => errors.push(
                            BlError::ValueError(format!(
                                "UV rollback changed layer identity at index {index}: expected {expected_pointer}, got {actual_pointer}"
                            )),
                        ),
                        Err(error) => errors.push(error),
                        _ => {}
                    },
                    Err(error) => errors.push(error),
                }
                for (property, expected_value) in [
                    ("active", expected.active),
                    ("active_render", expected.active_render),
                ] {
                    match actual.getattr(property) {
                        Ok(value) => match value.extract::<bool>() {
                            Ok(actual_value) if actual_value != expected_value => errors.push(
                                BlError::ValueError(format!(
                                    "UV rollback restored {property}={actual_value} at index {index}, expected {expected_value}"
                                )),
                            ),
                            Err(error) => errors.push(error.into()),
                            _ => {}
                        },
                        Err(error) => errors.push(error.into()),
                    }
                }
            }
        }
        Err(error) => errors.push(error.into()),
    }

    match combine_cleanup_errors(errors) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

struct ColorLayerSnapshot {
    pointer: usize,
    name: String,
    data_type: String,
    domain: String,
}

struct ColorStateSnapshot {
    layers: Vec<ColorLayerSnapshot>,
    active: Option<Py<PyAny>>,
    active_index: i64,
    default_name: String,
}

fn snapshot_color_state(
    py: Python<'_>,
    color_attributes: &Bound<'_, PyAny>,
) -> Result<ColorStateSnapshot> {
    let mut layers = Vec::new();
    for item in color_attributes.try_iter()? {
        let item = item?;
        layers.push(ColorLayerSnapshot {
            pointer: python_helpers::rna_pointer(item.as_any())?,
            name: item.getattr(intern!(py, "name"))?.extract()?,
            data_type: item.getattr(intern!(py, "data_type"))?.extract()?,
            domain: item.getattr(intern!(py, "domain"))?.extract()?,
        });
    }
    let active = color_attributes.getattr(intern!(py, "active_color"))?;
    let active = if active.is_none() {
        None
    } else {
        Some(active.unbind())
    };
    let active_index = color_attributes
        .getattr(intern!(py, "active_color_index"))?
        .extract()?;
    let default_name = color_attributes
        .getattr(intern!(py, "default_color_name"))?
        .extract()?;
    Ok(ColorStateSnapshot {
        layers,
        active,
        active_index,
        default_name,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "one restore-then-verify pass keeps every collected color rollback diagnostic together"
)]
fn restore_color_state(
    py: Python<'_>,
    color_attributes: &Bound<'_, PyAny>,
    previous: &ColorStateSnapshot,
) -> Result<()> {
    let mut errors = Vec::new();
    let restore_active = match &previous.active {
        Some(active) => color_attributes.setattr(intern!(py, "active_color"), active.bind(py)),
        None => color_attributes.setattr(intern!(py, "active_color"), py.None()),
    };
    if let Err(error) = restore_active {
        errors.push(error.into());
    }
    if let Err(error) =
        color_attributes.setattr(intern!(py, "active_color_index"), previous.active_index)
    {
        errors.push(error.into());
    }
    if let Err(error) = color_attributes.setattr(
        intern!(py, "default_color_name"),
        previous.default_name.as_str(),
    ) {
        errors.push(error.into());
    }

    match color_attributes.len() {
        Ok(actual) if actual != previous.layers.len() => errors.push(BlError::ValueError(format!(
            "color rollback restored {actual} attribute(s), expected {}",
            previous.layers.len()
        ))),
        Ok(_) => {}
        Err(error) => errors.push(error.into()),
    }
    let actual_active = match color_attributes.getattr(intern!(py, "active_color")) {
        Ok(value) => match optional_pointer(value.as_any()) {
            Ok(pointer) => pointer,
            Err(error) => {
                errors.push(error);
                None
            }
        },
        Err(error) => {
            errors.push(error.into());
            None
        }
    };
    let expected_active = match &previous.active {
        Some(active) => match python_helpers::rna_pointer(active.bind(py).as_any()) {
            Ok(pointer) => Some(pointer),
            Err(error) => {
                errors.push(error);
                None
            }
        },
        None => None,
    };
    if actual_active != expected_active {
        errors.push(BlError::ValueError(format!(
            "color rollback restored active identity {actual_active:?}, expected {expected_active:?}"
        )));
    }
    let actual_active_index = match color_attributes.getattr(intern!(py, "active_color_index")) {
        Ok(value) => match value.extract::<i64>() {
            Ok(index) => Some(index),
            Err(error) => {
                errors.push(error.into());
                None
            }
        },
        Err(error) => {
            errors.push(error.into());
            None
        }
    };
    if actual_active_index != Some(previous.active_index) {
        errors.push(BlError::ValueError(format!(
            "color rollback restored active index {actual_active_index:?}, expected {}",
            previous.active_index
        )));
    }
    match color_attributes.getattr(intern!(py, "default_color_name")) {
        Ok(value) => match value.extract::<String>() {
            Ok(actual) if actual != previous.default_name => {
                errors.push(BlError::ValueError(format!(
                    "color rollback restored default color {actual:?}, expected {:?}",
                    previous.default_name
                )));
            }
            Ok(_) => {}
            Err(error) => errors.push(error.into()),
        },
        Err(error) => errors.push(error.into()),
    }

    // Blender's color-attribute collection does not expose a lossless reorder operation. Verify
    // every returned pointer and structural descriptor in its original position; if an operator
    // introduced, removed, or reordered a collateral layer, report that uncertainty instead of
    // claiming the rollback restored the caller's collection.
    match color_attributes.try_iter() {
        Ok(iter) => {
            let mut current = Vec::new();
            for item in iter {
                match item {
                    Ok(item) => current.push(item),
                    Err(error) => errors.push(error.into()),
                }
            }
            if current.len() != previous.layers.len() {
                errors.push(BlError::ValueError(format!(
                    "color rollback collection shape changed: expected {} layer(s), got {}",
                    previous.layers.len(),
                    current.len()
                )));
            }
            for (index, expected) in previous.layers.iter().enumerate() {
                let Some(actual) = current.get(index) else {
                    break;
                };
                match python_helpers::rna_pointer(actual.as_any()) {
                    Ok(actual_pointer) if actual_pointer != expected.pointer => {
                        errors.push(BlError::ValueError(format!(
                            "color rollback changed layer identity at index {}: expected {}, got {}",
                            index, expected.pointer, actual_pointer
                        )));
                    }
                    Err(error) => errors.push(error),
                    Ok(_) => {}
                }
                for (property, expected_value) in [
                    ("name", expected.name.as_str()),
                    ("data_type", expected.data_type.as_str()),
                    ("domain", expected.domain.as_str()),
                ] {
                    match actual.getattr(property) {
                        Ok(value) => match value.extract::<String>() {
                            Ok(actual_value) if actual_value != expected_value => {
                                errors.push(BlError::ValueError(format!(
                                    "color rollback changed {property} at index {index}: expected {expected_value:?}, got {actual_value:?}"
                                )));
                            }
                            Err(error) => errors.push(error.into()),
                            Ok(_) => {}
                        },
                        Err(error) => errors.push(error.into()),
                    }
                }
            }
        }
        Err(error) => errors.push(error.into()),
    }
    match combine_cleanup_errors(errors) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Attribute-authoring ergonomics for the generated [`Mesh`] newtype.
///
/// Each bulk write is followed by a typed `foreach_get` readback. Integer and boolean values must
/// match exactly; floating-point values accept Blender's 32-bit storage within the module's schema
/// tolerance. A write or readback failure is reported as a structural mutation error when the
/// attribute may already have changed.
pub trait MeshAttributeExt: Sized {
    /// Copies metadata for every named mesh attribute, including storage types that this crate
    /// cannot read as typed Rust values.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when the mesh is in Edit Mode or an attribute's data length
    /// does not fit in `usize`, and [`BlError::PyError`] when a Python read fails or Blender
    /// reports an unknown data type or domain.
    fn attribute_info(&self, access: SessionAccess<'_, '_>) -> Result<Vec<MeshAttributeInfo>>;

    /// Reads one named attribute into owned Rust values. Missing names return `None`; unsupported
    /// storage or domains return [`BlError::ValueError`]. Values follow Blender's native domain
    /// order. Color components are scene-linear RGBA; byte colors retain quantized values.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when the mesh is in Edit Mode, the attribute's storage type
    /// or domain is unsupported, or its data length disagrees with the mesh domain size or the
    /// decoded readback, and [`BlError::PyError`] when a Python read fails or Blender reports an
    /// unknown data type or domain.
    fn read_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<MeshAttributeSnapshot>>;

    /// Reads a UV layer by verified UV-layer membership and returns one owned `[u, v]` pair per
    /// mesh loop. Names alone do not make an attribute a UV map.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when the mesh is in Edit Mode, the UV layer lacks `FLOAT2`
    /// `CORNER` attribute metadata, or its data length disagrees with the loop count or the decoded
    /// readback, and [`BlError::PyError`] when a Python read fails.
    fn read_uv_map(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<Vec<[f32; 2]>>>;

    /// Adds an empty named attribute (default values) of `data_type` on `domain`
    /// (`mesh.attributes.new(name, type, domain)`), returning it.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PyError`] when `mesh.attributes` cannot be read. A failure of
    /// `attributes.new`, such as Blender rejecting the name, type, or domain, is returned as
    /// [`BlError::PartialMutation`]; if the created attribute cannot be extracted it is removed and
    /// the failure is returned as [`BlError::PartialMutation`], or as
    /// [`BlError::PrimaryAndCleanup`] when that removal also fails.
    fn add_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        data_type: Attribute_data_type,
        domain: Attribute_domain,
    ) -> Result<Attribute>;

    /// Removes the attribute named `name`. Returns `Ok(true)` if one was removed, `Ok(false)`
    /// if none existed (idempotent).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::PyError`] when the attribute lookup fails. A failure of
    /// `attributes.remove` is returned as [`BlError::PartialMutation`] because Blender may have
    /// removed the attribute before raising.
    fn remove_attribute(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<bool>;

    /// Upserts a `FLOAT` attribute on `domain` and writes `values` (one float per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created). A failed write/readback is
    /// classified as [`BlError::PartialMutation`] when Blender may have committed the change.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when a component of `values` is not finite, `values.len()`
    /// differs from the domain's element count, or an existing attribute named `name` has a
    /// different type or domain; Python failures while reading the domain size or the existing
    /// attribute are returned as [`BlError::PyError`]. Once Blender is called to create or write
    /// the attribute, a Python failure or a readback mismatch is returned as
    /// [`BlError::PartialMutation`]. If removing a newly created attribute also fails during
    /// rollback, the error is returned as [`BlError::PrimaryAndCleanup`].
    fn set_float_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[f32],
    ) -> Result<Attribute>;

    /// Upserts an `INT` attribute on `domain` and writes `values` (one int per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created). A failed write/readback is
    /// classified as [`BlError::PartialMutation`] when Blender may have committed the change.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when `values.len()` differs from the domain's element count
    /// or an existing attribute named `name` has a different type or domain; Python failures while
    /// reading the domain size or the existing attribute are returned as [`BlError::PyError`]. Once
    /// Blender is called to create or write the attribute, a Python failure or a readback mismatch
    /// is returned as [`BlError::PartialMutation`]. If removing a newly created attribute also
    /// fails during rollback, the error is returned as [`BlError::PrimaryAndCleanup`].
    fn set_int_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[i32],
    ) -> Result<Attribute>;

    /// Upserts a `BOOLEAN` attribute on `domain` and writes `values` (one bool per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created). A failed write/readback is
    /// classified as [`BlError::PartialMutation`] when Blender may have committed the change.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when `values.len()` differs from the domain's element count
    /// or an existing attribute named `name` has a different type or domain; Python failures while
    /// reading the domain size or the existing attribute are returned as [`BlError::PyError`]. Once
    /// Blender is called to create or write the attribute, a Python failure or a readback mismatch
    /// is returned as [`BlError::PartialMutation`]. If removing a newly created attribute also
    /// fails during rollback, the error is returned as [`BlError::PrimaryAndCleanup`].
    fn set_bool_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[bool],
    ) -> Result<Attribute>;

    /// Upserts a `FLOAT_VECTOR` attribute on `domain` and writes `values` (3 floats per element).
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created). A failed write/readback is
    /// classified as [`BlError::PartialMutation`] when Blender may have committed the change.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when a component of `values` is not finite, `values.len()`
    /// differs from the domain's element count, or an existing attribute named `name` has a
    /// different type or domain; Python failures while reading the domain size or the existing
    /// attribute are returned as [`BlError::PyError`]. Once Blender is called to create or write
    /// the attribute, a Python failure or a readback mismatch is returned as
    /// [`BlError::PartialMutation`]. If removing a newly created attribute also fails during
    /// rollback, the error is returned as [`BlError::PrimaryAndCleanup`].
    fn set_vector_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 3]],
    ) -> Result<Attribute>;

    /// Upserts a `FLOAT_COLOR` color attribute on `domain` (`POINT` or `CORNER`) via
    /// `mesh.color_attributes`, sets it as the active color, and writes `values` as
    /// `[red, green, blue, alpha]` for each element in Blender's domain order. RGB components are
    /// scene-linear color values, matching Blender's `color` attribute; this method does not
    /// convert from sRGB. `POINT` values follow mesh vertex order; `CORNER` values follow mesh loop
    /// order.
    /// Active-color identity and collection index are read back after the write.
    ///
    /// A length that does not match the domain's element count returns [`BlError::ValueError`]
    /// and leaves the mesh unchanged (no attribute is created and the active color is not moved).
    /// If a later Blender operation fails, the prior active-color identity, exact default-color
    /// name, and collection count are restored when Blender permits it.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when a component of `values` is not finite, `domain` is not
    /// `POINT` or `CORNER`, `values.len()` differs from the domain's element count, or an existing
    /// attribute named `name` has a different type or domain; Python failures while reading the
    /// domain size or the existing attribute are returned as [`BlError::PyError`]. Once Blender is
    /// called to create, activate, or write the attribute, a Python failure, a readback mismatch,
    /// or a lost active-color identity or index is returned as [`BlError::PartialMutation`]. If
    /// restoring the prior color state or removing a newly created attribute also fails during
    /// rollback, the error is returned as [`BlError::PrimaryAndCleanup`].
    fn set_color_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 4]],
    ) -> Result<Attribute>;

    /// Upserts a UV map named `name` via `mesh.uv_layers.new`, sets it as the active render UV,
    /// and writes `uvs` (one UV per mesh loop / `CORNER` element).
    ///
    /// A length that does not match the loop count returns [`BlError::ValueError`] and leaves the
    /// mesh unchanged (no UV map is created and the active render UV is not moved).
    /// If a later Blender operation fails, the prior display-active and active-render identities,
    /// indices, per-layer flags, and collection count are restored when Blender permits it.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] when a UV component is not finite or `uvs.len()` differs
    /// from the mesh loop count; Python failures while reading the loop count or capturing the
    /// prior UV state are returned as [`BlError::PyError`]. Once Blender is called to create the
    /// layer, mark it active for rendering, or write its data, a Python failure, a readback
    /// mismatch, or a changed layer count or active-render identity is returned as
    /// [`BlError::PartialMutation`]. If restoring the prior UV state or removing a newly created
    /// layer also fails during rollback, the error is returned as [`BlError::PrimaryAndCleanup`].
    fn set_uv_map(&self, access: SessionAccess<'_, '_>, name: &str, uvs: &[[f32; 2]])
    -> Result<()>;
}

impl MeshAttributeExt for Mesh {
    fn attribute_info(&self, access: SessionAccess<'_, '_>) -> Result<Vec<MeshAttributeInfo>> {
        let py = access.checked_python()?;
        mesh_read_mode_preflight(self, py)?;
        let attributes = self.bind(py).getattr(intern!(py, "attributes"))?;
        attributes
            .try_iter()?
            .map(|attribute| owned_attribute_info(&attribute?, py))
            .collect()
    }

    fn read_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<MeshAttributeSnapshot>> {
        let py = access.checked_python()?;
        mesh_read_mode_preflight(self, py)?;
        let attributes = self.bind(py).getattr(intern!(py, "attributes"))?;
        let attribute = attributes.call_method1(intern!(py, "get"), (name,))?;
        if attribute.is_none() {
            return Ok(None);
        }
        let info = owned_attribute_info(&attribute, py)?;
        let data = read_attribute_data(self, py, &attribute, &info)?;
        Ok(Some(MeshAttributeSnapshot { info, data }))
    }

    fn read_uv_map(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<Vec<[f32; 2]>>> {
        let py = access.checked_python()?;
        mesh_read_mode_preflight(self, py)?;
        let Some((info, data)) = uv_layer_data(self, py, name)? else {
            return Ok(None);
        };
        checked_attribute_domain(self, py, &info)?;
        let values = python_helpers::foreach_get_f32(
            &data,
            py,
            Some("uv"),
            checked_component_len(&info, 2)?,
        )?;
        Ok(Some(float_rows::<2>(&info, &values)?))
    }

    fn add_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        data_type: Attribute_data_type,
        domain: Attribute_domain,
    ) -> Result<Attribute> {
        let py = access.checked_python()?;
        let attributes = self.bind(py).getattr(intern!(py, "attributes"))?;
        transaction::run("add mesh attribute", |runner| {
            let created = runner.non_restorable_dispatch(|| {
                mesh_geometry::fenced_outcome(|| {
                    attributes.call_method1(
                        intern!(py, "new"),
                        (name, data_type.as_py_name(), domain.as_py_name()),
                    )
                })
            })?;
            let rollback_attribute = created.clone().unbind();
            runner.register_rollback(move || {
                let result = mesh_geometry::fenced(|| {
                    attributes.call_method1(intern!(py, "remove"), (rollback_attribute.bind(py),))
                });
                result?;
                Ok(())
            });
            runner.non_restorable_step(|| Ok(created.extract()?))
        })
    }

    fn remove_attribute(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<bool> {
        use blr_sys::bpy::types::MeshMethods;

        let py = access.checked_python()?;
        let group = self.attributes(py)?;
        match group.get_by_key(py, name)? {
            None => Ok(false),
            Some(existing) => {
                transaction::run("remove mesh attribute", |runner| {
                    // Attribute removal has no cheap, lossless inverse (the prior element data
                    // may be arbitrarily large). If Blender reports an error after this call has
                    // started, preserve that uncertainty as structural PartialMutation.
                    runner.non_restorable_dispatch(|| {
                        mesh_geometry::fenced_outcome(|| {
                            group
                                .bind(py)
                                .call_method1(intern!(py, "remove"), (existing.bind(py),))
                        })
                        .map_attempted(|result| result.map(|_| ()))
                    })?;
                    Ok(true)
                })
            }
        }
    }

    fn set_float_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[f32],
    ) -> Result<Attribute> {
        validate_finite_components("float attribute", values.iter().copied())?;
        let py = access.checked_python()?;
        ensure_domain_len(self, py, domain, values.len(), 1)?;
        transaction::run("set mesh float attribute", |runner| {
            let attr = upsert_in_group(
                self,
                py,
                "attributes",
                name,
                Attribute_data_type::Float,
                domain,
                runner,
            )?;
            runner.non_restorable_dispatch(|| {
                dispatch_after_preflight(python_helpers::native_f32_array(py, values), |native| {
                    write_foreach(&attr, py, "value", native, ForeachReadback::F32(values))
                })
            })?;
            Ok(attr)
        })
    }

    fn set_int_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[i32],
    ) -> Result<Attribute> {
        let py = access.checked_python()?;
        ensure_domain_len(self, py, domain, values.len(), 1)?;
        transaction::run("set mesh int attribute", |runner| {
            let attr = upsert_in_group(
                self,
                py,
                "attributes",
                name,
                Attribute_data_type::Int,
                domain,
                runner,
            )?;
            runner.non_restorable_dispatch(|| {
                write_foreach(
                    &attr,
                    py,
                    "value",
                    values.to_vec(),
                    ForeachReadback::I32(values),
                )
            })?;
            Ok(attr)
        })
    }

    fn set_bool_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[bool],
    ) -> Result<Attribute> {
        let py = access.checked_python()?;
        ensure_domain_len(self, py, domain, values.len(), 1)?;
        transaction::run("set mesh boolean attribute", |runner| {
            let attr = upsert_in_group(
                self,
                py,
                "attributes",
                name,
                Attribute_data_type::Boolean,
                domain,
                runner,
            )?;
            runner.non_restorable_dispatch(|| {
                write_foreach(
                    &attr,
                    py,
                    "value",
                    values.to_vec(),
                    ForeachReadback::Bool(values),
                )
            })?;
            Ok(attr)
        })
    }

    fn set_vector_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 3]],
    ) -> Result<Attribute> {
        validate_finite_components("vector attribute", values.iter().flatten().copied())?;
        let py = access.checked_python()?;
        ensure_domain_len(self, py, domain, values.len(), 3)?;
        transaction::run("set mesh vector attribute", |runner| {
            let attr = upsert_in_group(
                self,
                py,
                "attributes",
                name,
                Attribute_data_type::FloatVector,
                domain,
                runner,
            )?;
            let flat = python_helpers::flatten(values);
            runner.non_restorable_dispatch(|| {
                dispatch_after_preflight(python_helpers::native_f32_array(py, &flat), |native| {
                    write_foreach(&attr, py, "vector", native, ForeachReadback::F32(&flat))
                })
            })?;
            Ok(attr)
        })
    }

    fn set_color_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        domain: Attribute_domain,
        values: &[[f32; 4]],
    ) -> Result<Attribute> {
        validate_finite_components("color attribute", values.iter().flatten().copied())?;
        let py = access.checked_python()?;
        ensure_color_domain(domain)?;
        ensure_domain_len(self, py, domain, values.len(), 4)?;
        let color_attributes = self.bind(py).getattr(intern!(py, "color_attributes"))?;
        let previous = snapshot_color_state(py, &color_attributes)?;
        transaction::run("set mesh color attribute", |runner| {
            // Collection state is restored before the first mutating call, so a failed create is
            // covered too. The created-attribute inverse is registered later and therefore runs
            // first on rollback.
            let rollback_color_attributes = &color_attributes;
            runner.register_rollback(move || {
                restore_color_state(py, rollback_color_attributes, &previous)
            });

            let attr = upsert_in_group(
                self,
                py,
                "color_attributes",
                name,
                Attribute_data_type::FloatColor,
                domain,
                runner,
            )?;
            let expected_pointer = runner
                .non_restorable_step(|| python_helpers::rna_pointer(attr.bind(py).as_any()))?;
            let expected_index = runner.non_restorable_step(|| {
                collection_index_by_pointer(&color_attributes, expected_pointer, "color attribute")
            })?;

            runner.non_restorable_dispatch(|| {
                mesh_geometry::fenced_outcome(|| {
                    color_attributes.setattr(intern!(py, "active_color"), attr.bind(py))
                })
            })?;
            let flat = python_helpers::flatten(values);
            runner.non_restorable_dispatch(|| {
                dispatch_after_preflight(python_helpers::native_f32_array(py, &flat), |native| {
                    write_foreach(&attr, py, "color", native, ForeachReadback::F32(&flat))
                })
            })?;
            runner.non_restorable_step(|| {
                let active = color_attributes.getattr(intern!(py, "active_color"))?;
                let actual = optional_pointer(active.as_any())?;
                let expected = python_helpers::rna_pointer(attr.bind(py).as_any())?;
                if actual != Some(expected) {
                    return Err(BlError::ValueError(
                        "color attribute write did not retain the requested active identity"
                            .to_owned(),
                    ));
                }
                let actual_index: i64 = color_attributes
                    .getattr(intern!(py, "active_color_index"))?
                    .extract()?;
                let expected_index = i64::try_from(expected_index).map_err(|_| {
                    BlError::ValueError("color attribute index does not fit in i64".to_owned())
                })?;
                if actual_index != expected_index {
                    return Err(BlError::ValueError(format!(
                        "color attribute write did not retain the requested active index: expected {expected_index}, got {actual_index}"
                    )));
                }
                Ok(())
            })?;
            Ok(attr)
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "UV state capture, mutation and verification share one rollback transaction"
    )]
    fn set_uv_map(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        uvs: &[[f32; 2]],
    ) -> Result<()> {
        use pyo3::types::PyDictMethods;

        validate_finite_components("UV map", uvs.iter().flatten().copied())?;
        let py = access.checked_python()?;
        ensure_domain_len(self, py, Attribute_domain::Corner, uvs.len(), 2)?;
        let uv_layers = self.bind(py).getattr(intern!(py, "uv_layers"))?;
        let existing = uv_layers.call_method1(intern!(py, "get"), (name,))?;
        // Blender's `MeshUVLoopLayer.active_render` setter changes the mesh's default-render
        // pointer and therefore every layer's derived flag; it does not change the separate
        // display-active UV pointer. Capture both collection pointers and every prior flag by
        // exact RNA handle so a later assignment/write failure can restore the complete state,
        // including a valid no-default pre-state.
        let mut previous_layers = Vec::new();
        for item in uv_layers.try_iter()? {
            let layer = item?;
            let active: bool = layer.getattr(intern!(py, "active"))?.extract()?;
            let active_render: bool = layer.getattr(intern!(py, "active_render"))?.extract()?;
            previous_layers.push(UvLayerSnapshot {
                layer: layer.unbind(),
                active,
                active_render,
            });
        }
        let previous_active = {
            let active = uv_layers.getattr(intern!(py, "active"))?;
            if active.is_none() {
                None
            } else {
                Some(active.unbind())
            }
        };
        let previous_active_index: i64 =
            uv_layers.getattr(intern!(py, "active_index"))?.extract()?;
        let previous_active_render = {
            let active = uv_layers.getattr(intern!(py, "active_render"))?;
            if active.is_none() {
                None
            } else {
                Some(active.unbind())
            }
        };
        let previous_active_render_index: i64 = uv_layers
            .getattr(intern!(py, "active_render_index"))?
            .extract()?;
        let previous_count = previous_layers.len();
        let creating = existing.is_none();

        transaction::run("set mesh UV map", |runner| {
            let rollback_state = UvStateSnapshot {
                layers: previous_layers,
                active: previous_active,
                active_index: previous_active_index,
                active_render: previous_active_render,
                active_render_index: previous_active_render_index,
            };
            let rollback_layers = &uv_layers;
            register_uv_restore(runner, move || {
                restore_uv_state(py, rollback_layers, &rollback_state)
            });

            let layer = if existing.is_none() {
                // Bypass positional `new`: Blender 5.2 made `name` keyword-only
                // (`UVLoopLayers.new(name="UVMap", do_init=True)`), so the positional call raises
                // `TypeError`.
                let kwargs = PyDict::new(py);
                kwargs.set_item(intern!(py, "name"), name)?;
                let created = runner.non_restorable_dispatch(|| {
                    mesh_geometry::fenced_outcome(|| {
                        uv_layers.call_method(intern!(py, "new"), (), Some(&kwargs))
                    })
                })?;
                let rollback_layer = created.clone().unbind();
                let rollback_layers = &uv_layers;
                // Register the inverse from the actual returned layer, not from `name` (which
                // Blender is free to uniquify).
                register_uv_remove(runner, move || {
                    let result = mesh_geometry::fenced(|| {
                        rollback_layers
                            .call_method1(intern!(py, "remove"), (rollback_layer.bind(py),))
                    });
                    result?;
                    Ok(())
                });
                created
            } else {
                existing.clone()
            };

            runner.non_restorable_dispatch(|| {
                mesh_geometry::fenced_outcome(|| layer.setattr(intern!(py, "active_render"), true))
            })?;
            let flat = python_helpers::flatten(uvs);
            runner.non_restorable_dispatch(|| {
                dispatch_after_preflight(
                    layer.getattr(intern!(py, "data")).map_err(Into::into),
                    |data| {
                        dispatch_after_preflight(
                            python_helpers::native_f32_array(py, &flat),
                            |native| {
                                write_foreach_data(
                                    &data,
                                    py,
                                    "uv",
                                    native,
                                    ForeachReadback::F32(&flat),
                                )
                            },
                        )
                    },
                )
            })?;
            runner.non_restorable_step(|| {
                let expected_count = previous_count + usize::from(creating);
                let actual_count = uv_layers.len()?;
                if actual_count != expected_count {
                    return Err(BlError::ValueError(format!(
                        "UV write changed the collection count to {actual_count}, expected {expected_count}"
                    )));
                }
                let active_render = uv_layers.getattr(intern!(py, "active_render"))?;
                let actual = optional_pointer(active_render.as_any())?;
                let expected = python_helpers::rna_pointer(layer.as_any())?;
                if actual != Some(expected) {
                    return Err(BlError::ValueError(
                        "UV write did not retain the requested active-render identity".to_owned(),
                    ));
                }
                let active_render_flag: bool =
                    layer.getattr(intern!(py, "active_render"))?.extract()?;
                if !active_render_flag {
                    return Err(BlError::ValueError(
                        "UV write did not enable active_render on the requested layer".to_owned(),
                    ));
                }
                let expected_render_index = collection_index_by_pointer(
                    &uv_layers,
                    expected,
                    "requested active-render UV layer",
                )?;
                let actual_render_index: i64 = uv_layers
                    .getattr(intern!(py, "active_render_index"))?
                    .extract()?;
                let expected_render_index = i64::try_from(expected_render_index).map_err(|_| {
                    BlError::ValueError("UV active-render index does not fit in i64".to_owned())
                })?;
                if actual_render_index != expected_render_index {
                    return Err(BlError::ValueError(format!(
                        "UV write did not retain the requested active-render index: expected {expected_render_index}, got {actual_render_index}"
                    )));
                }
                Ok(())
            })?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_tracing;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeUvState {
        created: bool,
        active: bool,
        events: Vec<&'static str>,
    }

    fn fake_uv_plan(fail_at: Option<usize>) -> Result<Rc<RefCell<FakeUvState>>> {
        let state = Rc::new(RefCell::new(FakeUvState::default()));
        let attempts = Rc::new(RefCell::new(0_usize));
        let step = |state: &Rc<RefCell<FakeUvState>>,
                    attempts: &Rc<RefCell<usize>>,
                    name: &'static str,
                    mutate: fn(&mut FakeUvState)| {
            let index = *attempts.borrow();
            *attempts.borrow_mut() += 1;
            let mut state = state.borrow_mut();
            state.events.push(name);
            mutate(&mut state);
            if fail_at == Some(index) {
                Err(BlError::ValueError(format!("fake UV step {name} failed")))
            } else {
                Ok(())
            }
        };

        let result = transaction::run("fake UV map", |runner| {
            let restore_state = Rc::clone(&state);
            // The production helper registers this before creation. A newly-created layer's
            // inverse is registered after the create returns, so reverse execution must remove
            // the layer before restoring the prior active flags.
            register_uv_restore(runner, move || {
                let mut state = restore_state.borrow_mut();
                state.events.push("restore");
                state.active = false;
                Ok(())
            });

            let create_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                step(&create_state, &attempts, "create", |state| {
                    state.created = true;
                })
            })?;
            let remove_state = Rc::clone(&state);
            register_uv_remove(runner, move || {
                let mut state = remove_state.borrow_mut();
                state.events.push("remove");
                state.created = false;
                Ok(())
            });

            let active_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                step(&active_state, &attempts, "active", |state| {
                    state.active = true;
                })
            })?;
            let write_state = Rc::clone(&state);
            runner.non_restorable_step(|| step(&write_state, &attempts, "write", |_| {}))?;
            Ok(())
        });

        if fail_at.is_some() {
            assert!(result.is_err(), "injected uv failure must fail");
        } else {
            result?;
        }
        Ok(state)
    }

    #[test]
    fn uv_rollback_removes_created_layer_before_restoring_flags_at_each_later_failure() {
        for fail_at in 0..=2 {
            let state = fake_uv_plan(Some(fail_at)).expect("fake plan returns state");
            let state = state.borrow();
            match fail_at {
                0 => {
                    assert_eq!(state.events, ["create", "restore"]);
                    assert!(
                        state.created,
                        "failed creation has no exact returned inverse"
                    );
                }
                1 => {
                    assert_eq!(
                        state.events,
                        ["create", "active", "remove", "restore"],
                        "later uv failure must remove before restoring"
                    );
                    assert!(
                        !state.created,
                        "later uv failure must remove the created layer"
                    );
                    assert!(
                        !state.active,
                        "later uv failure must restore the active flag"
                    );
                }
                2 => {
                    assert_eq!(
                        state.events,
                        ["create", "active", "write", "remove", "restore"],
                        "uv write failure must remove before restoring"
                    );
                    assert!(
                        !state.created,
                        "uv write failure must remove the created layer"
                    );
                    assert!(
                        !state.active,
                        "uv write failure must restore the active flag"
                    );
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn uv_cleanup_aggregation_retains_every_restore_error() {
        let error = combine_cleanup_errors(vec![
            BlError::ValueError("first restore failed".to_owned()),
            BlError::ValueError("second restore failed".to_owned()),
        ])
        .expect("two cleanup errors must combine");
        let rendered = error.to_string();
        assert!(
            rendered.contains("first restore failed"),
            "first cleanup error must be retained"
        );
        assert!(
            rendered.contains("second restore failed"),
            "second cleanup error must be retained"
        );
    }

    #[test]
    fn uv_restore_recovers_display_identity_index_and_render_flags_after_removal() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"class Layer:\n    def __init__(self, token, active=False, active_render=False):\n        self.token = token\n        self.active = active\n        self.active_render = active_render\n    def as_pointer(self):\n        return self.token\n\nclass Layers:\n    def __init__(self, items):\n        self.items = items\n        self.active = items[0] if items else None\n        self.active_index = 0\n        self.active_render = items[0] if items else None\n        self.active_render_index = 0\n    def __iter__(self):\n        return iter(self.items)\n    def __len__(self):\n        return len(self.items)\n",
                c"uv_restore_state_test.py",
                c"uv_restore_state_test",
            )?;
            let uv_layer_class = module.getattr(intern!(py, "Layer"))?;
            let first = uv_layer_class.call1((11_u64, false, true))?;
            let second = uv_layer_class.call1((22_u64, true, false))?;
            let uv_collection_class = module.getattr(intern!(py, "Layers"))?;
            let layers = uv_collection_class.call1(([first.clone(), second.clone()],))?;

            // Model the post-remove state: the newly-created layer is already gone, while the
            // two pre-existing layers retain their exact RNA identities.
            let snapshot = UvStateSnapshot {
                layers: vec![
                    UvLayerSnapshot {
                        layer: first.clone().unbind(),
                        active: false,
                        active_render: true,
                    },
                    UvLayerSnapshot {
                        layer: second.clone().unbind(),
                        active: true,
                        active_render: false,
                    },
                ],
                active: Some(second.clone().unbind()),
                active_index: 1,
                active_render: Some(first.clone().unbind()),
                active_render_index: 0,
            };
            layers.setattr(intern!(py, "active"), first.clone())?;
            layers.setattr(intern!(py, "active_index"), 0_i64)?;
            layers.setattr(intern!(py, "active_render"), second.clone())?;
            layers.setattr(intern!(py, "active_render_index"), 1_i64)?;
            first.setattr(intern!(py, "active"), true)?;
            first.setattr(intern!(py, "active_render"), false)?;
            second.setattr(intern!(py, "active"), false)?;
            second.setattr(intern!(py, "active_render"), true)?;

            restore_uv_state(py, &layers, &snapshot)?;

            assert_eq!(layers.len()?, 2, "uv restore must preserve both layers");
            assert_eq!(
                layers
                    .getattr(intern!(py, "active_index"))?
                    .extract::<i64>()?,
                1
            );
            assert_eq!(
                python_helpers::rna_pointer(layers.getattr(intern!(py, "active"))?.as_any())?,
                22
            );
            assert_eq!(
                python_helpers::rna_pointer(
                    layers.getattr(intern!(py, "active_render"))?.as_any()
                )?,
                11
            );
            assert_eq!(
                layers
                    .getattr(intern!(py, "active_render_index"))?
                    .extract::<i64>()?,
                0
            );
            assert!(
                !first.getattr(intern!(py, "active"))?.extract::<bool>()?,
                "first uv layer must not remain active"
            );
            assert!(
                first
                    .getattr(intern!(py, "active_render"))?
                    .extract::<bool>()?,
                "first uv layer must retain its render flag"
            );
            assert!(
                second.getattr(intern!(py, "active"))?.extract::<bool>()?,
                "second uv layer must be active"
            );
            assert!(
                !second
                    .getattr(intern!(py, "active_render"))?
                    .extract::<bool>()?,
                "second uv layer must not retain its render flag"
            );
            Ok(())
        })
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeAttributeState {
        generic: Vec<(usize, String)>,
        colors: Vec<(usize, String)>,
        active_color: Option<usize>,
        default_color_name: String,
        next: usize,
        step: usize,
        fail_at: usize,
        events: Vec<&'static str>,
    }

    fn fake_attribute_step(
        state: &Rc<RefCell<FakeAttributeState>>,
        name: &'static str,
        mutate: impl FnOnce(&mut FakeAttributeState),
    ) -> Result<()> {
        let mut state = state.borrow_mut();
        let step = state.step;
        state.step += 1;
        state.events.push(name);
        mutate(&mut state);
        if step == state.fail_at {
            Err(BlError::ValueError(format!(
                "fake attribute step {name} failed"
            )))
        } else {
            Ok(())
        }
    }

    #[test]
    fn generic_attribute_failure_removes_exact_uniquified_identity() {
        for fail_at in 0..=2 {
            let state = Rc::new(RefCell::new(FakeAttributeState {
                generic: vec![(10, "Attr".to_owned())],
                next: 20,
                fail_at,
                ..FakeAttributeState::default()
            }));
            let result = transaction::run("fake generic attribute", |runner| {
                let create_state = Rc::clone(&state);
                let created = runner.non_restorable_step(|| {
                    fake_attribute_step(&create_state, "create", |state| {
                        let id = state.next;
                        state.next += 1;
                        state.generic.push((id, "Attr.001".to_owned()));
                    })?;
                    Ok(20_usize)
                })?;
                let remove_state = Rc::clone(&state);
                runner.register_rollback(move || {
                    let mut state = remove_state.borrow_mut();
                    state.events.push("remove");
                    state.generic.retain(|(id, _)| *id != created);
                    Ok(())
                });
                let extract_state = Rc::clone(&state);
                runner.non_restorable_step(|| {
                    fake_attribute_step(&extract_state, "extract", |_| {})
                })?;
                let write_state = Rc::clone(&state);
                runner
                    .non_restorable_step(|| fake_attribute_step(&write_state, "write", |_| {}))?;
                Ok(created)
            });
            let error = result.expect_err("injected generic failure must fail");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "generic attribute failure must report partial mutation"
            );
            let state = state.borrow();
            if fail_at == 0 {
                assert_eq!(
                    state.generic,
                    [(10, "Attr".to_owned()), (20, "Attr.001".to_owned())]
                );
                assert_eq!(state.events, ["create"]);
            } else {
                assert_eq!(state.generic, [(10, "Attr".to_owned())]);
                assert_eq!(
                    state.events.last(),
                    Some(&"remove"),
                    "generic attribute rollback must remove the created identity"
                );
            }
        }
    }

    #[test]
    fn color_attribute_failure_restores_active_identity_and_empty_default() {
        let state = Rc::new(RefCell::new(FakeAttributeState {
            colors: vec![(30, "Old".to_owned())],
            active_color: Some(30),
            next: 40,
            fail_at: 2,
            ..FakeAttributeState::default()
        }));
        let previous_active = state.borrow().active_color;
        let previous_default = state.borrow().default_color_name.clone();
        let result = transaction::run("fake color attribute", |runner| {
            let restore_state = Rc::clone(&state);
            let restore_default = previous_default.clone();
            runner.register_rollback(move || {
                let mut state = restore_state.borrow_mut();
                state.events.push("restore");
                state.active_color = previous_active;
                state.default_color_name = restore_default;
                Ok(())
            });
            let create_state = Rc::clone(&state);
            let created = runner.non_restorable_step(|| {
                fake_attribute_step(&create_state, "create", |state| {
                    let id = state.next;
                    state.next += 1;
                    state.colors.push((id, "Col.001".to_owned()));
                })?;
                Ok(40_usize)
            })?;
            let remove_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = remove_state.borrow_mut();
                state.events.push("remove");
                state.colors.retain(|(id, _)| *id != created);
                Ok(())
            });
            let active_state = Rc::clone(&state);
            runner.non_restorable_step(|| {
                fake_attribute_step(&active_state, "active", |state| {
                    state.active_color = Some(created);
                })
            })?;
            let write_state = Rc::clone(&state);
            runner.non_restorable_step(|| fake_attribute_step(&write_state, "write", |_| {}))?;
            Ok(created)
        });
        let error = result.expect_err("injected color write failure must fail");
        assert!(
            matches!(error, BlError::PartialMutation { .. }),
            "color attribute failure must report partial mutation"
        );
        let state = state.borrow();
        assert_eq!(state.colors, [(30, "Old".to_owned())]);
        assert_eq!(state.active_color, Some(30));
        assert_eq!(
            state.default_color_name, "",
            "color rollback must restore the empty default name"
        );
        assert_eq!(
            state.events,
            ["create", "active", "write", "remove", "restore"]
        );
    }

    #[test]
    fn color_restore_recovers_active_identity_and_empty_default_name() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"class Color:\n    def __init__(self, token, name):\n        self.token = token\n        self.name = name\n        self.data_type = 'FLOAT_COLOR'\n        self.domain = 'CORNER'\n    def as_pointer(self):\n        return self.token\n\nclass Colors:\n    def __init__(self, items):\n        self.items = items\n        self.active_color = items[0] if items else None\n        self.active_color_index = 0 if items else -1\n        self.default_color_name = ''\n    def __iter__(self):\n        return iter(self.items)\n    def __len__(self):\n        return len(self.items)\n",
                c"color_restore_state_test.py",
                c"color_restore_state_test",
            )?;
            let color_class = module.getattr(intern!(py, "Color"))?;
            let first = color_class.call1((31_u64, "first"))?;
            let second = color_class.call1((42_u64, "second"))?;
            let colors = module
                .getattr(intern!(py, "Colors"))?
                .call1(([first.clone(), second.clone()],))?;
            let snapshot = snapshot_color_state(py, &colors)?;
            colors.setattr(intern!(py, "active_color"), second.clone())?;
            colors.setattr(intern!(py, "active_color_index"), 1_i64)?;
            colors.setattr(intern!(py, "default_color_name"), "changed")?;
            restore_color_state(py, &colors, &snapshot)?;
            assert_eq!(
                python_helpers::rna_pointer(colors.getattr(intern!(py, "active_color"))?.as_any())?,
                31,
                "color restore must recover the original active identity"
            );
            assert_eq!(
                colors
                    .getattr(intern!(py, "active_color_index"))?
                    .extract::<i64>()?,
                0,
                "color restore must recover the original active index"
            );
            assert_eq!(
                colors
                    .getattr(intern!(py, "default_color_name"))?
                    .extract::<String>()?,
                "",
                "color restore must recover the empty default name"
            );

            let order_snapshot = snapshot_color_state(py, &colors)?;
            colors.setattr(intern!(py, "items"), [second, first.clone()])?;
            let error = restore_color_state(py, &colors, &order_snapshot)
                .expect_err("collateral color-layer reorder must be reported");
            assert!(
                error.to_string().contains("changed layer identity"),
                "color restore must report a changed layer identity"
            );

            let empty_colors = module
                .getattr(intern!(py, "Colors"))?
                .call1((Vec::<Py<PyAny>>::new(),))?;
            let empty_snapshot = snapshot_color_state(py, &empty_colors)?;
            empty_colors.setattr(intern!(py, "default_color_name"), "changed")?;
            restore_color_state(py, &empty_colors, &empty_snapshot)?;
            assert!(
                empty_colors.getattr(intern!(py, "active_color"))?.is_none(),
                "empty color collection must restore no active layer"
            );
            Ok(())
        })
    }

    #[test]
    fn finite_attribute_preflight_rejects_every_float_family_before_mutation() {
        let cases = [
            ("float attribute", 1_usize),
            ("vector attribute", 3_usize),
            ("color attribute", 4_usize),
            ("UV map", 2_usize),
        ];
        let mut mutation_count = 0_usize;
        for (family, width) in cases {
            for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut values = vec![0.25_f32; width * 2];
                let bad_index = width + width / 2;
                values[bad_index] = bad;
                let before = mutation_count;
                let result = (|| {
                    validate_finite_components(family, values.iter().copied())?;
                    mutation_count += 1;
                    Ok::<(), BlError>(())
                })();
                assert!(
                    matches!(result, Err(BlError::ValueError(message)) if message.contains(family)
                        && message.contains("must be finite")),
                    "{family} must reject {bad:?}"
                );
                assert_eq!(
                    mutation_count, before,
                    "{family} non-finite preflight must leave the mutation seam untouched"
                );
            }
        }

        validate_finite_components("finite", [0.0_f32, 1.0, -2.0]).expect("finite values pass");
        mutation_count += 1;
        assert_eq!(
            mutation_count, 1,
            "finite values must pass the preflight once"
        );
    }

    #[test]
    fn uv_restore_attempts_every_layer_and_collection_error() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"class Failing:\n    def __init__(self, message):\n        object.__setattr__(self, '_message', message)\n    def __setattr__(self, key, value):\n        raise RuntimeError(self._message)\n",
                c"uv_restore_test.py",
                c"uv_restore_test",
            )?;
            let failing = module.getattr(intern!(py, "Failing"))?;
            let first = failing.call1(("first layer restore failed",))?;
            let second = failing.call1(("second layer restore failed",))?;
            let collection = failing.call1(("collection restore failed",))?;
            let error = restore_uv_state(
                py,
                &collection,
                &UvStateSnapshot {
                    layers: vec![
                        UvLayerSnapshot {
                            layer: first.unbind(),
                            active: false,
                            active_render: false,
                        },
                        UvLayerSnapshot {
                            layer: second.unbind(),
                            active: false,
                            active_render: false,
                        },
                    ],
                    active: None,
                    active_index: 0,
                    active_render: None,
                    active_render_index: 0,
                },
            )
            .expect_err("all injected restoration calls must fail");
            let rendered = error.to_string();
            assert!(
                rendered.contains("first layer restore failed"),
                "first uv layer restore error must be retained"
            );
            assert!(
                rendered.contains("second layer restore failed"),
                "second uv layer restore error must be retained"
            );
            assert!(
                rendered.contains("collection restore failed"),
                "uv collection restore error must be retained"
            );
            Ok(())
        })
    }

    #[test]
    fn typed_foreach_readback_accepts_float_storage_and_exact_integer_values() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"class Data:
    def __init__(self, values):
        self.values = list(values)
        self.mismatch = False
    def foreach_set(self, _elem, values): self.values = list(values)
    def foreach_get(self, _elem, out):
        for index, value in enumerate(self.values):
            out[index] = value + 2.0e-6 if self.mismatch else value
",
                c"foreach_readback_test.py",
                c"foreach_readback_test",
            )?;
            let data_class = module.getattr(intern!(py, "Data"))?;

            let float_data = data_class.call1(([0.0_f32, 0.0_f32],))?;
            let expected_float = [0.25_f32, 0.75_f32];
            write_foreach_data(
                &float_data,
                py,
                "value",
                expected_float.to_vec(),
                ForeachReadback::F32(&expected_float),
            )
            .into_result()?;

            let int_data = data_class.call1(([0_i32, 0_i32],))?;
            let expected_int = [-4_i32, 9_i32];
            write_foreach_data(
                &int_data,
                py,
                "value",
                expected_int.to_vec(),
                ForeachReadback::I32(&expected_int),
            )
            .into_result()?;

            let bool_data = data_class.call1(([false, false],))?;
            let expected_bool = [true, false];
            write_foreach_data(
                &bool_data,
                py,
                "value",
                expected_bool.to_vec(),
                ForeachReadback::Bool(&expected_bool),
            )
            .into_result()?;

            let mismatch_data = data_class.call1(([0.0_f32],))?;
            mismatch_data.setattr(intern!(py, "mismatch"), true)?;
            let mismatch_expected = [0.5_f32];
            let restored = Rc::new(RefCell::new(false));
            let restore = Rc::clone(&restored);
            let result = transaction::run("fake attribute readback", |runner| {
                runner.non_restorable_step(|| Ok(()))?;
                runner.register_rollback(move || {
                    *restore.borrow_mut() = true;
                    Ok(())
                });
                runner.non_restorable_dispatch(|| {
                    write_foreach_data(
                        &mismatch_data,
                        py,
                        "value",
                        vec![0.5_f32],
                        ForeachReadback::F32(&mismatch_expected),
                    )
                })?;
                Ok(())
            });
            let error = result.expect_err("mismatched readback must fail");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "readback mismatch must report partial mutation"
            );
            assert!(
                *restored.borrow(),
                "readback failure must run the exact inverse"
            );
            Ok(())
        })
    }

    #[test]
    fn boolean_foreach_readback_requires_exact_buffer_length() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"class Data:\n    def __init__(self, values): self.values = values\n    def foreach_get(self, _elem, out):\n        del out[:]\n        out.extend(self.values)\n",
                c"bool_attribute_length_test.py",
                c"bool_attribute_length_test",
            )?;
            let data_class = module.getattr(intern!(py, "Data"))?;

            for values in [&[0][..], &[0, 1, 0][..]] {
                let data = data_class.call1((values,))?;
                let error = foreach_get_bool(data.as_any(), py, "value", 2)
                    .expect_err("a resized boolean buffer must fail length validation");
                assert!(
                    matches!(error, BlError::ValueError(message)
                    if message.contains("readback returned") && message.contains("expected exactly 2")),
                    "resized boolean buffer must fail exact length validation"
                );
            }

            let empty = data_class.call1((Vec::<i8>::new(),))?;
            let empty_values = foreach_get_bool(empty.as_any(), py, "value", 0)?;
            assert!(
                empty_values.is_empty(),
                "an empty attribute must read back no values, got {empty_values:?}"
            );
            let valid = data_class.call1(([0, 1],))?;
            assert_eq!(
                foreach_get_bool(valid.as_any(), py, "value", 2)?,
                [false, true]
            );
            Ok(())
        })
    }

    #[test]
    fn foreach_readback_mismatch_is_partial_and_runs_exact_rollback() {
        let restored = Rc::new(RefCell::new(false));
        let result = transaction::run("fake attribute write", |runner| {
            runner.non_restorable_step(|| Ok(()))?;
            let rollback = Rc::clone(&restored);
            runner.register_rollback(move || {
                *rollback.borrow_mut() = true;
                Ok(())
            });
            runner
                .non_restorable_step(|| validate_f32_readback("value", &[0.5], &[0.5 + 2.0e-6]))?;
            Ok(())
        });
        let error = result.expect_err("a silent foreach mismatch must fail");
        assert!(
            matches!(error, BlError::PartialMutation { .. }),
            "foreach readback mismatch must report partial mutation"
        );
        assert!(*restored.borrow(), "readback failure must run the inverse");
    }

    #[test]
    fn typed_attribute_readback_comparators_keep_exact_and_tolerant_boundaries() {
        assert!(
            validate_f32_readback("value", &[0.5], &[0.5 + 0.5e-6]).is_ok(),
            "float readback within tolerance must pass"
        );
        assert!(
            validate_f32_readback("value", &[0.5], &[0.5 + 2.0e-6]).is_err(),
            "float readback beyond tolerance must fail"
        );
        assert!(
            validate_i32_readback("value", &[1, -2], &[1, -2]).is_ok(),
            "matching integer readback must pass"
        );
        assert!(
            validate_i32_readback("value", &[1], &[2]).is_err(),
            "mismatched integer readback must fail"
        );
        assert!(
            validate_bool_readback("value", &[true, false], &[true, false]).is_ok(),
            "matching boolean readback must pass"
        );
        assert!(
            validate_bool_readback("value", &[true], &[false]).is_err(),
            "mismatched boolean readback must fail"
        );
    }

    #[test]
    fn owned_attribute_read_preflight_checks_component_overflow_and_flat_width() {
        let mut info = MeshAttributeInfo {
            name: "wide".to_owned(),
            data_type: Attribute_data_type::FloatVector,
            domain: Attribute_domain::Point,
            len: usize::MAX,
            is_internal: false,
        };
        assert!(
            checked_component_len(&info, 3).is_err(),
            "component count overflow must fail"
        );

        info.len = 1;
        assert!(
            float_rows::<3>(&info, &[1.0, 2.0]).is_err(),
            "incomplete float row must fail"
        );
        assert_eq!(
            float_rows::<3>(&info, &[1.0, 2.0, 3.0]).expect("valid row"),
            [[1.0, 2.0, 3.0]]
        );
    }

    #[test]
    fn attribute_row_reservation_failure_is_a_value_error_without_allocating() {
        let info = MeshAttributeInfo {
            name: "oversized".to_owned(),
            data_type: Attribute_data_type::Float,
            domain: Attribute_domain::Point,
            len: usize::MAX,
            is_internal: false,
        };

        let error = reserve_attribute_rows::<1>(&info)
            .expect_err("an unrepresentable row capacity must fail fallibly");
        assert!(
            matches!(error, BlError::ValueError(message)
            if message.contains("unable to allocate") && message.contains("oversized")),
            "oversized attribute rows must fail allocation"
        );
    }

    #[test]
    fn integer_read_rejects_unrepresentable_buffer_before_foreach_dispatch() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"class Data:\n    def __init__(self): self.calls = 0\n    def foreach_get(self, _elem, _out): self.calls += 1\n",
                c"integer_attribute_buffer_test.py",
                c"integer_attribute_buffer_test",
            )?;
            let data = module.getattr(intern!(py, "Data"))?.call0()?;
            let error = foreach_get_i32(data.as_any(), py, "value", usize::MAX)
                .expect_err("an overflowing byte count must fail before allocation");
            assert!(
                matches!(error, BlError::ValueError(message) if message.contains("overflows")),
                "unrepresentable integer buffer must fail before dispatch"
            );
            let calls: usize = data.getattr(intern!(py, "calls"))?.extract()?;
            assert_eq!(calls, 0, "overflow must fail before Python dispatch");
            Ok(())
        })
    }
}
