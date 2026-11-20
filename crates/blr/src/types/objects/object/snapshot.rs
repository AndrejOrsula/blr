//! Object-level owned mesh snapshot sources and coordinate conversion.

use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Depsgraph, Mesh, Object, Object_type};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny};
use pyo3::types::PyAnyMethods;

use super::{DataLayers, MeshSnapshotSource};

use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::mesh_geometry;
use crate::types::objects::mesh_geometry::{
    MeshCoordinateSpace, MeshSnapshot, MeshSnapshotOptions,
};
use crate::{bpy, runtime};

fn document_epoch() -> Result<u64> {
    runtime::current_document_epoch()
}

fn ensure_document_epoch(access: SessionAccess<'_, '_>, expected: u64) -> Result<()> {
    access.ensure_document_epoch(expected)
}

fn mesh_data(object: &Object, access: SessionAccess<'_, '_>) -> Result<Mesh> {
    use blr_sys::bpy::types::ObjectMethods;

    let py = access.checked_python()?;
    if object.r#type(py)? != Object_type::Mesh {
        return Err(BlError::ValueError(
            "original mesh snapshots require a mesh object".to_owned(),
        ));
    }
    let mesh = object
        .data(py)?
        .ok_or_else(|| BlError::ValueError("mesh object has no data block".to_owned()))?
        .downcast::<Mesh>(py)?;
    if mesh
        .bind(py)
        .getattr(intern!(py, "is_editmode"))?
        .extract::<bool>()?
    {
        return Err(BlError::ValueError(
            "cannot snapshot an original mesh while it is in Edit Mode".to_owned(),
        ));
    }
    Ok(mesh)
}

fn read_world_matrix(value: &Bound<'_, PyAny>) -> Result<[[f64; 4]; 4]> {
    let mut matrix = [[0.0_f64; 4]; 4];
    let mut rows = 0;
    for row in value.try_iter()? {
        if rows == 4 {
            return Err(BlError::ValueError("world matrix must be 4x4".to_owned()));
        }
        let row = row?;
        let mut columns = 0;
        for component in row.try_iter()? {
            if columns == 4 {
                return Err(BlError::ValueError("world matrix must be 4x4".to_owned()));
            }
            matrix[rows][columns] = component?.extract::<f64>()?;
            columns += 1;
        }
        if columns != 4 {
            return Err(BlError::ValueError("world matrix must be 4x4".to_owned()));
        }
        rows += 1;
    }
    if rows != 4 {
        return Err(BlError::ValueError("world matrix must be 4x4".to_owned()));
    }
    Ok(matrix)
}

fn evaluated_world_matrix(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
) -> Result<[[f64; 4]; 4]> {
    use blr_sys::bpy::types::IDMethods;

    let py = access.checked_python()?;
    let evaluated = object
        .evaluated_get(py, depsgraph)?
        .downcast::<Object>(py)?;
    read_world_matrix(&evaluated.bind(py).getattr(intern!(py, "matrix_world"))?)
}

fn synchronized_original_world_matrix(
    object: &Object,
    access: SessionAccess<'_, '_>,
    expected_epoch: u64,
) -> Result<[[f64; 4]; 4]> {
    let py = access.checked_python()?;
    let context = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?;
    let view_layer = context.getattr(intern!(py, "view_layer"))?;
    let update =
        mesh_geometry::fenced(|| view_layer.call_method0(intern!(py, "update")).map(|_| ()));
    update?;
    ensure_document_epoch(access, expected_epoch)?;

    let depsgraph = bpy::evaluated_depsgraph_get(py)?;
    let matrix = evaluated_world_matrix(object, access, &depsgraph)?;
    mesh_geometry::validate_world_transform(matrix)?;
    Ok(matrix)
}

fn updated_evaluated_world_matrix(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    expected_epoch: u64,
) -> Result<[[f64; 4]; 4]> {
    let py = access.checked_python()?;
    let update = mesh_geometry::fenced(|| {
        depsgraph
            .bind(py)
            .call_method0(intern!(py, "update"))
            .map(|_| ())
    });
    update?;
    ensure_document_epoch(access, expected_epoch)?;

    let matrix = evaluated_world_matrix(object, access, depsgraph)?;
    mesh_geometry::validate_world_transform(matrix)?;
    Ok(matrix)
}
/// Maps the snapshot option's named flag to the evaluated-mesh data-layer choice.
fn requested_layers(options: &MeshSnapshotOptions) -> DataLayers {
    if options.preserve_all_data_layers {
        DataLayers::PreserveAll
    } else {
        DataLayers::Minimal
    }
}

/// Applies an optional world transform matrix to a local mesh snapshot.
fn apply_world_transform(
    mut snapshot: MeshSnapshot,
    matrix: Option<[[f64; 4]; 4]>,
) -> Result<MeshSnapshot> {
    if let Some(matrix) = matrix {
        snapshot.transform_world(matrix)?;
    }
    Ok(snapshot)
}

/// Captures an original-mesh snapshot in local or world coordinates.
fn original_mesh_snapshot(
    object: &Object,
    access: SessionAccess<'_, '_>,
    world: bool,
    options: &MeshSnapshotOptions,
    expected_epoch: u64,
) -> Result<MeshSnapshot> {
    use crate::types::objects::mesh_geometry::MeshGeometryExt;

    // Type and mode are directly inspectable; reject them before a World update can
    // invalidate an unrelated evaluated-mesh reservation. Do not carry this data handle
    // across the update: a document epoch change may invalidate its RNA wrapper.
    mesh_data(object, access)?;
    let matrix = if world {
        Some(synchronized_original_world_matrix(
            object,
            access,
            expected_epoch,
        )?)
    } else {
        None
    };
    ensure_document_epoch(access, expected_epoch)?;
    // Reacquire after synchronization and the epoch check before reading mesh buffers.
    let mesh = mesh_data(object, access)?;
    let snapshot = mesh.snapshot(access, options)?;
    apply_world_transform(snapshot, matrix)
}

/// Updates the supplied dependency graph inside the evaluated-mesh fence and checks epoch.
fn update_evaluated_depsgraph(
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    expected_epoch: u64,
) -> Result<()> {
    let py = access.checked_python()?;
    let update = mesh_geometry::fenced(|| {
        depsgraph
            .bind(py)
            .call_method0(intern!(py, "update"))
            .map(|_| ())
    });
    update?;
    ensure_document_epoch(access, expected_epoch)
}

/// Captures an evaluated-mesh snapshot in local or world coordinates.
fn evaluated_mesh_snapshot(
    object: &Object,
    access: SessionAccess<'_, '_>,
    depsgraph: &Depsgraph,
    world: bool,
    options: &MeshSnapshotOptions,
    expected_epoch: u64,
) -> Result<MeshSnapshot> {
    use super::ObjectExt;
    use crate::types::objects::mesh_geometry::MeshGeometryExt;

    // Updating first is essential: both the evaluated mesh and its object matrix must
    // come from the same synchronized graph state. update() invalidates prior slots even
    // when Blender reports an error after partially dispatching the update.
    let matrix = if world {
        Some(updated_evaluated_world_matrix(
            object,
            access,
            depsgraph,
            expected_epoch,
        )?)
    } else {
        update_evaluated_depsgraph(access, depsgraph, expected_epoch)?;
        None
    };

    object.with_evaluated_mesh(
        access,
        depsgraph,
        requested_layers(options),
        |_access, evaluated| {
            // The world matrix was read from this source graph after update and checked
            // before reading any bulk geometry buffers.
            let snapshot = evaluated.snapshot(access, options)?;
            apply_world_transform(snapshot, matrix)
        },
    )
}

pub(super) fn mesh_snapshot(
    object: &Object,
    access: SessionAccess<'_, '_>,
    source: MeshSnapshotSource<'_>,
    space: MeshCoordinateSpace,
    options: &MeshSnapshotOptions,
) -> Result<MeshSnapshot> {
    // Reject invalid requests before synchronizing Blender or reserving an evaluated temporary.
    options.validate()?;
    let expected_epoch = document_epoch()?;
    let world = space == MeshCoordinateSpace::World;

    match source {
        MeshSnapshotSource::Original => {
            original_mesh_snapshot(object, access, world, options, expected_epoch)
        }
        MeshSnapshotSource::Evaluated(depsgraph) => {
            evaluated_mesh_snapshot(object, access, depsgraph, world, options, expected_epoch)
        }
    }
}
