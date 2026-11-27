//! End-to-end runtime integration: drives the full scene-authoring → render pipeline through the
//! public `blr` API in a single program, exercising every extension-trait slice together (object
//! creation, materials, lights, world, camera intrinsics, render passes, keyframes, frame control
//! and rendering to a file).
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded `bpy`;
//! run `bash scripts/run_live_tests.sh --only render_pipeline` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::{
        BlResult, BlendProject, BlenderSession, DataLayers, ImageFormatSettings_file_format,
        Light_type, Object, Object_rotation_mode, ObjectExt, PrimitiveUvs, PyObjectBase, SceneExt,
        TempOverride,
    };
    use blr::{BlError, Material, Scene, bpy};
    use pyo3::prelude::Python;
    use pyo3::types::{PyAnyMethods, PyDictMethods};
    use std::f64::consts::FRAC_PI_3;
    use std::fs;

    fn action_data_paths(py: Python<'_>, object: &Object) -> BlResult<Vec<String>> {
        let animation_data = object
            .bind(py)
            .getattr(pyo3::intern!(py, "animation_data"))?;
        if animation_data.is_none() {
            return Ok(Vec::new());
        }
        let action = animation_data.getattr(pyo3::intern!(py, "action"))?;
        if action.is_none() {
            return Ok(Vec::new());
        }
        let action_slot = animation_data.getattr(pyo3::intern!(py, "action_slot"))?;
        let mut paths = Vec::new();
        for layer in action.getattr(pyo3::intern!(py, "layers"))?.try_iter()? {
            let layer = layer?;
            for strip in layer.getattr(pyo3::intern!(py, "strips"))?.try_iter()? {
                let strip = strip?;
                let channelbag =
                    strip.call_method1(pyo3::intern!(py, "channelbag"), (&action_slot,))?;
                if channelbag.is_none() {
                    continue;
                }
                for curve in channelbag
                    .getattr(pyo3::intern!(py, "fcurves"))?
                    .try_iter()?
                {
                    paths.push(curve?.getattr(pyo3::intern!(py, "data_path"))?.extract()?);
                }
            }
        }
        Ok(paths)
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender render scenario reads clearest as one sequence"
    )]
    fn render_pipeline() -> BlResult<()> {
        use blr::prelude::{CameraMethods, LightMethods, SceneMethods};
        use blr::raw::blr_sys::bpy::types::WorldMethods;
        use blr::{
            CameraExt, LightExt, MaterialExt, ObjectPrimitivesExt, ViewLayerExt, ViewLayerPasses,
            WorldExt,
        };
        use pyo3::types::PyDict;

        // pyo3 is built without `auto-initialize` (Blender ships a static-only libpython), so the
        // embedded interpreter must be started explicitly before the first `Python::attach`.
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            // Start from a factory-empty scene (no world, no camera).
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let scene = Scene::current(access)?.expect("context scene");
            let worlds = py
                .import(pyo3::intern!(py, "bpy"))?
                .getattr(pyo3::intern!(py, "data"))?
                .getattr(pyo3::intern!(py, "worlds"))?;
            let world_count = worlds.len()?;
            assert!(
                scene.try_world(access)?.is_none(),
                "factory-empty scene unexpectedly has a world"
            );
            assert_eq!(worlds.len()?, world_count, "lookup must not create a world");

            // 1. Geometry: a cube with real faces so the render is non-trivial.
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // 2. Material (slice: materials) — node-based PBR, assigned to the cube.
            let material = Material::try_new(access, "RedMetal")?;
            material.set_pbr(access, [0.8, 0.1, 0.1, 1.0], 0.7, 0.3)?;
            cube.add_material(access, &material)?;

            // 3. Light (slice: lighting) — a sun, reached via the data-block downcast.
            // set_energy is the LightExt bridge; set_color is the generated LightMethods setter,
            // imported locally for this test.
            let sun =
                Object::try_new_light(access, Light_type::Sun, [4.0, 4.0, 8.0], [0.6, 0.0, 0.8])?;
            let light = sun.light_data(access)?;
            light.set_energy(access, 5.0)?;
            light.set_color(py, &[1.0, 0.95, 0.9])?;

            // 4. World (slice: world) — create + assign an environment and set its background.
            let world = scene.ensure_world(access)?;
            assert_eq!(worlds.len()?, world_count + 1);
            let found_world = scene.try_world(access)?.expect("assigned world");
            assert_eq!(
                found_world
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                world
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?
            );
            let same_world = scene.ensure_world(access)?;
            assert_eq!(worlds.len()?, world_count + 1, "ensure_world is idempotent");
            assert_eq!(
                same_world
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                world
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?
            );
            let scene_world = scene.bind(py).getattr(pyo3::intern!(py, "world"))?;
            assert_eq!(
                scene_world
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                world
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                "scene retains the exact world returned by ensure_world"
            );
            assert!(world.use_nodes(py)?, "new world did not enable nodes");
            world.set_background(access, [0.05, 0.05, 0.08, 1.0], 1.0)?;

            // 5. Camera (slice: camera) — intrinsics via the data-block, then made the scene camera.
            let camera = Object::try_new_camera(access, [7.0, -7.0, 5.0], [1.1, 0.0, 0.785])?;
            let camera_data = camera.camera_data(access)?;
            camera_data.set_clip(access, 0.1, 1000.0)?; // CameraExt combo
            camera_data.set_sensor(access, 36.0, 24.0)?; // CameraExt combo
            camera_data.set_lens(py, 50.0)?; // generated CameraMethods (imported locally)

            // The hand layer validates camera type and verifies the assigned RNA identity.
            scene.set_active_camera(access, Some(&camera))?;

            // 6. Render passes (slice: passes) — enable depth/normal/object-index observation channels.
            bpy::context::view_layer(py)?
                .expect("context view layer")
                .set_observation_passes(
                    access,
                    ViewLayerPasses {
                        depth: true,
                        normal: true,
                        object_index: true,
                    },
                )?;

            // 7. Animation (slice: anim) — keyframe the cube moving up over a frame range.
            scene.set_frame_range(access, 1, 24)?;
            scene.set_frame(access, 1)?;
            let first = cube.keyframe_transform(access, Some(1))?;
            assert!(first.all_inserted(), "keyframe outcome: {first:?}");
            cube.translate(access, [0.0, 0.0, 2.0])?;
            let last = cube.keyframe_transform(access, Some(24))?;
            assert!(last.all_inserted(), "keyframe outcome: {last:?}");
            scene.set_frame(access, 12)?; // evaluate a mid-range frame
            // The locally imported SceneMethods getter reflects the frame change.
            assert_eq!(
                scene.frame_current(py)?,
                12,
                "set_frame did not update frame_current"
            );

            // 8. Render (slice: render) — small still to a temp PNG, then assert the file landed.
            let dir = tempfile::tempdir().expect("create temporary render directory");
            let out = dir.path().join("frame");
            scene.set_render_resolution(access, 64, 64)?;
            scene.set_render_format(access, ImageFormatSettings_file_format::Png)?;
            scene.render_to_file(access, &out)?;

            let png = out.with_extension("png");
            assert!(png.exists(), "render did not write {}", png.display());
            let bytes = fs::metadata(&png)
                .expect("read rendered PNG metadata")
                .len();
            assert!(bytes > 0, "rendered PNG is empty");

            // 9. Multi-scene targeting — verify render_to_file targets `self`, not context.scene.
            //
            // Create a second scene, make it the context scene, then call render_to_file on the
            // *original* scene. The output must land at the original scene's path, proving that
            // the `temp_override(scene=self)` guard directs the operator to `self` not to the
            // context scene.
            let other_scene: Scene = py
                .import(pyo3::intern!(py, "bpy"))?
                .getattr(pyo3::intern!(py, "data"))?
                .getattr(pyo3::intern!(py, "scenes"))?
                .call_method1(pyo3::intern!(py, "new"), ("OtherScene",))?
                .extract()?;
            // Make `other_scene` the context scene so a naive (unfixed) implementation would
            // render to the wrong path.
            {
                let context_overrides = PyDict::new(py);
                context_overrides.set_item(pyo3::intern!(py, "scene"), other_scene.bind(py))?;
                TempOverride::with(access, &context_overrides, |access| {
                    // While context.scene == other_scene, render the original scene to a new path.
                    let out2 = dir.path().join("frame2");
                    scene.set_render_resolution(access, 8, 8)?;
                    scene.render_to_file(access, &out2)?;
                    let png2 = out2.with_extension("png");
                    assert!(
                        png2.exists(),
                        "multi-scene render did not write {} (render targeted wrong scene)",
                        png2.display()
                    );
                    Ok(())
                })?;
            }

            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn keyframe_transform_is_euler_only_and_explicit_rotation_channels_work() -> BlResult<()> {
        use blr::prelude::ObjectMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            let euler = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            let outcome = euler.keyframe_transform(access, Some(1))?;
            assert!(
                outcome.all_inserted(),
                "Euler keyframe outcome: {outcome:?}"
            );
            let euler_paths = action_data_paths(py, &euler)?;
            for channel in ["location", "rotation_euler", "scale"] {
                assert!(
                    euler_paths.iter().any(|path| path == channel),
                    "keyframe_transform must insert {channel}; paths: {euler_paths:?}"
                );
            }

            let quaternion = Object::try_new_mesh(access, [2.0, 0.0, 0.0], [0.0; 3])?;
            quaternion.set_rotation_mode(py, &Object_rotation_mode::Quaternion)?;
            quaternion.set_rotation_quaternion(py, &[0.923_879_5, 0.0, 0.382_683_4, 0.0])?;
            let quaternion_outcome = quaternion.keyframe_transform(access, Some(1))?;
            assert!(
                quaternion_outcome.all_inserted(),
                "Euler-only helper still reports its three requested channels: {quaternion_outcome:?}"
            );
            let quaternion_paths = action_data_paths(py, &quaternion)?;
            assert!(
                quaternion_paths.iter().any(|path| path == "rotation_euler"),
                "Euler-only helper must create its documented Euler channel: {quaternion_paths:?}"
            );
            assert!(
                quaternion_paths
                    .iter()
                    .all(|path| path != "rotation_quaternion"),
                "Euler-only helper must leave the active quaternion channel to the caller: {quaternion_paths:?}"
            );
            assert!(
                quaternion.insert_keyframe(access, "rotation_quaternion", Some(2))?,
                "explicit quaternion keyframe insertion failed"
            );
            let quaternion_paths = action_data_paths(py, &quaternion)?;
            assert!(
                quaternion_paths
                    .iter()
                    .any(|path| path == "rotation_quaternion"),
                "explicit quaternion keyframe must create its active channel: {quaternion_paths:?}"
            );

            let axis_angle = Object::try_new_mesh(access, [4.0, 0.0, 0.0], [0.0; 3])?;
            axis_angle.set_rotation_mode(py, &Object_rotation_mode::AxisAngle)?;
            axis_angle.set_rotation_axis_angle(py, &[FRAC_PI_3, 0.0, 0.0, 1.0])?;
            assert!(
                axis_angle.insert_keyframe(access, "rotation_axis_angle", Some(1))?,
                "explicit axis-angle keyframe insertion failed"
            );
            let axis_angle_paths = action_data_paths(py, &axis_angle)?;
            assert!(
                axis_angle_paths
                    .iter()
                    .any(|path| path == "rotation_axis_angle"),
                "explicit axis-angle keyframe must create its active channel: {axis_angle_paths:?}"
            );
            assert!(
                axis_angle_paths.iter().all(|path| path != "rotation_euler"),
                "explicit axis-angle keyframe must not create Euler channel: {axis_angle_paths:?}"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires live Blender 5.3.0; run one test per process in the bpy image"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn scene_camera_acquisition_and_assignment_contract() -> BlResult<()> {
        use blr::{MeshGeometryExt, ObjectPrimitivesExt};

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let scene = Scene::current(access)?.expect("factory scene");
            let current = Scene::current(access)?.expect("current scene");
            let pointer = |scene: &Scene| -> BlResult<usize> {
                Ok(scene
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract()?)
            };
            assert_eq!(pointer(&scene)?, pointer(&current)?);
            assert!(
                scene.active_camera(access)?.is_none(),
                "factory scene unexpectedly has an active camera"
            );

            let camera = Object::try_new_camera(access, [0.0; 3], [0.0; 3])?;
            scene.set_active_camera(access, Some(&camera))?;
            let assigned = scene.active_camera(access)?.expect("assigned camera");
            assert_eq!(
                assigned
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                camera
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?
            );

            // A successful camera clear dispatch invalidates any held evaluated-mesh lease.
            let dispatch_cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut held = dispatch_cube.evaluated_mesh(access, &depsgraph)?;
            scene.set_active_camera(access, None)?;
            assert!(
                matches!(
                    held.positions(access),
                    Err(BlError::ValueError(message))
                        if message == "evaluated mesh owner was invalidated; cleanup is unavailable"
                ),
                "clearing the scene camera must invalidate held evaluated-mesh access"
            );
            assert!(
                matches!(
                    held.close(access),
                    Err(BlError::ValueError(message))
                        if message == "evaluated mesh owner was invalidated; cleanup is unavailable"
                ),
                "clearing the scene camera must make held evaluated-mesh cleanup unavailable"
            );
            scene.set_active_camera(access, Some(&camera))?;

            // Blender accepts this camera even though it is linked to another scene.
            let foreign_scene: Scene = py
                .import(pyo3::intern!(py, "bpy"))?
                .getattr(pyo3::intern!(py, "data"))?
                .getattr(pyo3::intern!(py, "scenes"))?
                .call_method1(pyo3::intern!(py, "new"), ("ForeignCameraScene",))?
                .extract()?;
            foreign_scene.set_active_camera(access, Some(&camera))?;
            let foreign_camera = foreign_scene
                .active_camera(access)?
                .expect("foreign-scene camera");
            assert_eq!(
                foreign_camera
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                camera
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?
            );

            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            cube.with_evaluated_mesh(access, &depsgraph, DataLayers::Minimal, |access, mesh| {
                let before = mesh.positions(access)?;
                let error = scene
                    .set_active_camera(access, Some(&cube))
                    .expect_err("a mesh object must be rejected as the camera");
                assert!(
                    matches!(error, BlError::ValueError(_)),
                    "using a mesh as the camera returned an unexpected error: {error:?}"
                );
                assert_eq!(mesh.positions(access)?, before);
                Ok(())
            })?;
            let preserved = scene
                .active_camera(access)?
                .expect("prior camera preserved");
            assert_eq!(
                preserved
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?,
                camera
                    .bind(py)
                    .call_method0(pyo3::intern!(py, "as_pointer"))?
                    .extract::<usize>()?
            );

            scene.set_active_camera(access, None)?;
            assert!(
                scene.active_camera(access)?.is_none(),
                "clearing the active camera did not leave the scene empty"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires live Blender 5.3.0; run one test per process in the bpy image"]
    fn scene_world_lookup_propagates_removed_rna_error() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let scenes = py
                .import(pyo3::intern!(py, "bpy"))?
                .getattr(pyo3::intern!(py, "data"))?
                .getattr(pyo3::intern!(py, "scenes"))?;
            let scene: Scene = scenes
                .call_method1(pyo3::intern!(py, "new"), ("RemovedWorldLookup",))?
                .extract()?;
            scenes.call_method1(pyo3::intern!(py, "remove"), (&scene,))?;

            assert!(
                scene.try_world(access).is_err(),
                "a removed scene getter failure must not become None"
            );
            Ok(())
        })
    }
}
