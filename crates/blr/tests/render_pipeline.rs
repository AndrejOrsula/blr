//! End-to-end runtime integration: drives the full scene-authoring → render pipeline through the
//! public `blr` API in a single program, exercising every extension-trait slice together (object
//! creation, materials, lights, world, camera intrinsics, render passes, keyframes, frame control
//! and rendering to a file).
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded `bpy`;
//! run it with `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{ImageFormatSettings_file_format, Light_type, Material, Object};
    use pyo3::prelude::*;
    use pyo3::types::PyDictMethods;
    use tempfile::tempdir;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn render_pipeline() -> BlResult<()> {
        // pyo3 is built without `auto-initialize` (Blender ships a static-only libpython), so the
        // embedded interpreter must be started explicitly before the first `Python::attach`.
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            // Start from a factory-empty scene (no world, no camera).
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let scene = blr::bpy::context::scene(py)?.expect("context scene");

            // 1. Geometry: a cube with real faces so the render is non-trivial.
            let cube = Object::new_mesh_primitive_cube(
                access,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // 2. Material (slice: materials) — node-based PBR, assigned to the cube.
            let material = Material::new(access, "RedMetal")?;
            material.set_pbr(access, [0.8, 0.1, 0.1, 1.0], 0.7, 0.3)?;
            cube.add_material(access, &material)?;

            // 3. Light (slice: lighting) — a sun, reached via the data-block downcast.
            // set_energy is the LightExt bridge; set_color is the generated LightMethods setter,
            // reachable here only because the prelude now re-exports the generated method traits.
            let sun = Object::new_light(access, Light_type::Sun, [4.0, 4.0, 8.0], [0.6, 0.0, 0.8])?;
            let light = sun.light_data(access)?;
            light.set_energy(access, 5.0)?;
            light.set_color(py, &[1.0, 0.95, 0.9])?;

            // 4. World (slice: world) — create + assign an environment and set its background.
            let worlds = py
                .import(pyo3::intern!(py, "bpy"))?
                .getattr(pyo3::intern!(py, "data"))?
                .getattr(pyo3::intern!(py, "worlds"))?;
            let world_count = worlds.len()?;
            let world = scene.ensure_world(access)?;
            assert_eq!(worlds.len()?, world_count + 1);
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
            assert!(world.use_nodes(py)?);
            world.set_background(access, [0.05, 0.05, 0.08, 1.0], 1.0)?;

            // 5. Camera (slice: camera) — intrinsics via the data-block, then made the scene camera.
            let camera = Object::new_camera(access, [7.0, -7.0, 5.0], [1.1, 0.0, 0.785])?;
            let camera_data = camera.camera_data(access)?;
            camera_data.set_clip(access, 0.1, 1000.0)?; // CameraExt combo
            camera_data.set_sensor(access, 36.0, 24.0)?; // CameraExt combo
            camera_data.set_lens(py, 50.0)?; // generated CameraMethods (via prelude)

            // Generated SceneMethods setter (via prelude); a nullable pointer, hence `Some`.
            scene.set_camera(py, Some(camera.clone_ref(py)))?;

            // 6. Render passes (slice: passes) — enable depth/normal/object-index observation channels.
            blr::bpy::context::view_layer(py)?
                .expect("context view layer")
                .set_observation_passes(access, true, true, true)?;

            // 7. Animation (slice: anim) — keyframe the cube moving up over a frame range.
            scene.set_frame_range(access, 1, 24)?;
            scene.set_frame(access, 1)?;
            let first = cube.keyframe_transform(access, Some(1))?;
            assert!(first.all_inserted(), "keyframe outcome: {first:?}");
            cube.translate(access, [0.0, 0.0, 2.0])?;
            let last = cube.keyframe_transform(access, Some(24))?;
            assert!(last.all_inserted(), "keyframe outcome: {last:?}");
            scene.set_frame(access, 12)?; // evaluate a mid-range frame
                                          // Generated SceneMethods getter (via prelude) reflects the frame change.
            assert_eq!(
                scene.frame_current(py)?,
                12,
                "set_frame did not update frame_current"
            );

            // 8. Render (slice: render) — small still to a temp PNG, then assert the file landed.
            let dir = tempdir().unwrap();
            let out = dir.path().join("frame");
            scene.set_render_resolution(access, 64, 64)?;
            scene.set_render_format(access, ImageFormatSettings_file_format::Png)?;
            scene.render_to_file(access, &out)?;

            let png = out.with_extension("png");
            assert!(png.exists(), "render did not write {}", png.display());
            let bytes = std::fs::metadata(&png).unwrap().len();
            assert!(bytes > 0, "rendered PNG is empty");

            // 9. Multi-scene targeting — verify render_to_file targets `self`, not context.scene.
            //
            // Create a second scene, make it the context scene, then call render_to_file on the
            // *original* scene. The output must land at the original scene's path, proving that
            // the `temp_override(scene=self)` guard directs the operator to `self` not to the
            // context scene.
            let other_scene: blr::Scene = py
                .import(pyo3::intern!(py, "bpy"))?
                .getattr(pyo3::intern!(py, "data"))?
                .getattr(pyo3::intern!(py, "scenes"))?
                .call_method1(pyo3::intern!(py, "new"), ("OtherScene",))?
                .extract()?;
            // Make `other_scene` the context scene so a naive (unfixed) implementation would
            // render to the wrong path.
            {
                let ctx_overrides = pyo3::types::PyDict::new(py);
                ctx_overrides.set_item(pyo3::intern!(py, "scene"), other_scene.bind(py))?;
                let mut ctx_guard = blr::TempOverride::new(access, &ctx_overrides)?;
                let primary: BlResult<()> = (|| {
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
                })();
                let cleanup = ctx_guard
                    .close(access)
                    .and_then(|()| ctx_guard.close(access));
                match (primary, cleanup) {
                    (Ok(()), Ok(())) => {}
                    (Err(primary), Ok(())) => return Err(primary),
                    (Err(primary), Err(cleanup)) => {
                        return Err(BlError::PrimaryAndCleanup {
                            primary: Box::new(primary),
                            cleanup: Box::new(cleanup),
                        })
                    }
                    (Ok(()), Err(cleanup)) => return Err(cleanup),
                }
            }

            Ok(())
        })
    }
}
