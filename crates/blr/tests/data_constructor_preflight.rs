//! Live checks that constructors backed by Blender data APIs reject invalid inputs safely.

#[cfg(test)]
mod tests {
    use blr::prelude::PyObjectBase;
    use blr::project::BlendProject;
    use blr::raw::pyo3::{Python, intern};
    use blr::result::BlResult;
    use blr::runtime::BlenderSession;
    use blr::types::{Collection, Object, PrimitiveUvs};
    use blr::{BlError, CollectionExt, bpy};
    use pyo3::types::PyAnyMethods;
    use std::collections::HashSet;

    fn context_state(py: Python<'_>) -> BlResult<(Option<i64>, HashSet<i64>, Option<String>)> {
        use blr::raw::blr_sys::bpy::types::IDMethods;

        let active_object = bpy::context_manifest::active_object(py)?;
        let active = active_object
            .as_ref()
            .map(|object| object.session_uid(py))
            .transpose()?;
        let mode = active_object
            .as_ref()
            .map(|object| {
                object
                    .bind(py)
                    .getattr(intern!(py, "mode"))?
                    .extract::<String>()
                    .map_err(BlError::from)
            })
            .transpose()?;
        let selected = bpy::context_manifest::selected_objects(py)?
            .iter()
            .map(|object| object.session_uid(py).map_err(Into::into))
            .collect::<BlResult<HashSet<_>>>()?;
        Ok((active, selected, mode))
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn invalid_data_constructor_transforms_leave_blender_state_untouched() -> BlResult<()> {
        use blr::types::ObjectExt;
        use blr::{MeshGeometryExt, ObjectPrimitivesExt};

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate, // calc_uvs
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            cube.set_active(access)?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut held = cube.evaluated_mesh(access, &depsgraph)?;

            let bpy = py.import(intern!(py, "bpy"))?;
            let data = bpy.getattr(intern!(py, "data"))?;
            let objects = data.getattr(intern!(py, "objects"))?;
            let armatures = data.getattr(intern!(py, "armatures"))?;
            let check_unchanged = |object_count: usize,
                                   armature_count: usize,
                                   context: &(Option<i64>, HashSet<i64>, Option<String>),
                                   label: &str|
             -> BlResult<()> {
                assert_eq!(
                    objects.len()?,
                    object_count,
                    "{label} changed object inventory"
                );
                assert_eq!(
                    armatures.len()?,
                    armature_count,
                    "{label} changed armature inventory"
                );
                assert_eq!(context_state(py)?, *context, "{label} changed context");
                assert!(
                    held.positions(access).is_ok(),
                    "{label} invalidated an existing evaluated-mesh reservation"
                );
                Ok(())
            };

            let collection = Collection::try_new(access, "PreflightCollection")?;
            let invalid_collection_locations = [
                [f64::NAN, 0.0, 0.0],
                [0.0, f64::INFINITY, 0.0],
                [f64::from(f32::MAX) * 2.0, 0.0, 0.0],
            ];
            for (index, location) in invalid_collection_locations.into_iter().enumerate() {
                let object_count = objects.len()?;
                let armature_count = armatures.len()?;
                let context = context_state(py)?;
                let error = Object::try_new_collection_instance(access, &collection, location)
                    .expect_err("invalid collection-instance location must fail");
                assert!(
                    matches!(error, BlError::ValueError(_)),
                    "invalid collection-instance location must be ValueError: {error:?}"
                );
                check_unchanged(
                    object_count,
                    armature_count,
                    &context,
                    &format!("collection location {index}"),
                )?;
            }

            let invalid_armature_transforms = [
                ([f64::NAN, 0.0, 0.0], [0.0; 3]),
                ([0.0; 3], [0.0, f64::NEG_INFINITY, 0.0]),
                ([0.0; 3], [0.0, 0.0, f64::MAX]),
            ];
            for (index, (location, rotation)) in invalid_armature_transforms.into_iter().enumerate()
            {
                let object_count = objects.len()?;
                let armature_count = armatures.len()?;
                let context = context_state(py)?;
                let error = Object::try_new_armature(access, location, rotation)
                    .expect_err("invalid armature transform must fail");
                assert!(
                    matches!(error, BlError::ValueError(_)),
                    "invalid armature transform must be ValueError: {error:?}"
                );
                check_unchanged(
                    object_count,
                    armature_count,
                    &context,
                    &format!("armature transform {index}"),
                )?;
            }

            held.close(access).expect("release retained evaluated mesh");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "the requested coordinates are exact in f32, so Blender stores them unchanged"
    )]
    fn valid_data_constructor_transforms_still_create_named_objects() -> BlResult<()> {
        use blr::raw::blr_sys::bpy::types::IDMethods;
        use blr::types::ObjectExt;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let collection = Collection::try_new(access, "ValidConstructorCollection")?;
            let instance =
                Object::try_new_collection_instance(access, &collection, [1.25, -2.5, 3.75])?;
            assert_eq!(instance.name(py)?, "Collection Instance");
            let instance_location = instance.bind(py).getattr(intern!(py, "location"))?;
            let instance_location = [
                instance_location.get_item(0)?.extract::<f64>()?,
                instance_location.get_item(1)?.extract::<f64>()?,
                instance_location.get_item(2)?.extract::<f64>()?,
            ];
            assert_eq!(instance_location, [1.25, -2.5, 3.75]);

            let armature =
                Object::try_new_armature(access, [-4.0, 5.5, 6.25], [0.125, -0.25, 0.5])?;
            assert_eq!(armature.name(py)?, "Armature");
            let location = armature.bind(py).getattr(intern!(py, "location"))?;
            let rotation = armature.bind(py).getattr(intern!(py, "rotation_euler"))?;
            for (actual, expected) in [
                (location, [-4.0, 5.5, 6.25]),
                (rotation, [0.125, -0.25, 0.5]),
            ] {
                for (index, expected) in expected.into_iter().enumerate() {
                    let actual = actual.get_item(index)?.extract::<f64>()?;
                    assert!(
                        (actual - expected).abs() < 1e-6,
                        "armature coordinate {index}: got {actual}, expected {expected}"
                    );
                }
            }
            Ok(())
        })
    }
}
