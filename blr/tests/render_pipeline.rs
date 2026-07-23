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
            let _blend = BlendProject::empty(py)?;
            let scene = blr::bpy::context::scene(py)?.expect("context scene");

            // 1. Geometry: a cube with real faces so the render is non-trivial.
            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // 2. Material (slice: materials) — node-based PBR, assigned to the cube.
            let material = Material::new(py, "RedMetal")?;
            material.set_pbr(py, [0.8, 0.1, 0.1, 1.0], 0.7, 0.3)?;
            cube.add_material(py, &material)?;

            // 3. Light (slice: lighting) — a sun, reached via the data-block downcast.
            // set_energy is the LightExt bridge; set_color is the generated LightMethods setter,
            // reachable here only because the prelude now re-exports the generated method traits.
            let sun = Object::new_light(py, Light_type::Sun, [4.0, 4.0, 8.0], [0.6, 0.0, 0.8])?;
            let light = sun.light_data(py)?;
            light.set_energy(py, 5.0)?;
            light.set_color(py, &[1.0, 0.95, 0.9])?;

            // 4. World (slice: world) — create + assign an environment and set its background.
            scene
                .ensure_world(py)?
                .set_background(py, [0.05, 0.05, 0.08, 1.0], 1.0)?;

            // 5. Camera (slice: camera) — intrinsics via the data-block, then made the scene camera.
            let camera = Object::new_camera(py, [7.0, -7.0, 5.0], [1.1, 0.0, 0.785])?;
            let camera_data = camera.camera_data(py)?;
            camera_data.set_clip(py, 0.1, 1000.0)?; // CameraExt combo
            camera_data.set_sensor(py, 36.0, 24.0)?; // CameraExt combo
            camera_data.set_lens(py, 50.0)?; // generated CameraMethods (via prelude)

            // Generated SceneMethods setter (via prelude); a nullable pointer, hence `Some`.
            scene.set_camera(py, Some(camera.clone_ref(py)))?;

            // 6. Render passes (slice: passes) — enable depth/normal/object-index observation channels.
            blr::bpy::context::view_layer(py)?
                .expect("context view layer")
                .set_observation_passes(py, true, true, true)?;

            // 7. Animation (slice: anim) — keyframe the cube moving up over a frame range.
            scene.set_frame_range(py, 1, 24)?;
            scene.set_frame(py, 1)?;
            cube.keyframe_transform(py, Some(1))?;
            cube.translate(py, [0.0, 0.0, 2.0])?;
            cube.keyframe_transform(py, Some(24))?;
            scene.set_frame(py, 12)?; // evaluate a mid-range frame
                                      // Generated SceneMethods getter (via prelude) reflects the frame change.
            assert_eq!(
                scene.frame_current(py)?,
                12,
                "set_frame did not update frame_current"
            );

            // 8. Render (slice: render) — small still to a temp PNG, then assert the file landed.
            let dir = tempdir().unwrap();
            let out = dir.path().join("frame");
            scene.set_render_resolution(py, 64, 64)?;
            scene.set_render_format(py, ImageFormatSettings_file_format::Png)?;
            scene.render_to_file(py, &out)?;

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
                let _ctx_guard = blr::TempOverride::new(py, &ctx_overrides)?;
                // While context.scene == other_scene, render the original scene to a new path.
                let out2 = dir.path().join("frame2");
                scene.set_render_resolution(py, 8, 8)?;
                scene.render_to_file(py, &out2)?;
                let png2 = out2.with_extension("png");
                assert!(
                    png2.exists(),
                    "multi-scene render did not write {} (render targeted wrong scene)",
                    png2.display()
                );
            }

            Ok(())
        })
    }
}
