//! Focused live coverage for public helpers that are not reached by the broader workflow tests:
//! animation rendering, point-cloud/text/volume object constructors, and view-layer copy/empty.
//!
//! These tests are `#[ignore]`d because they need the embedded Blender `bpy` runtime. The live
//! runners discover this file and execute each ignored test in its own process.

mod common;

#[cfg(test)]
mod tests {
    use crate::common;
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, ImageFormatSettings_file_format, Object,
        ObjectExt, PyObjectBase, PyTypeMarker, SceneExt, ViewLayerExt, ViewLayerMethods,
        ViewLayerPasses, bpy,
    };
    use blr::raw::blr_sys::bpy::types::{ObjectMethods, RenderSettingsMethods, SceneMethods};
    use blr::{Object_type, ViewLayer};
    use pyo3::intern;
    use pyo3::prelude::{PyAnyMethods, Python};
    use std::{fs, io};

    fn assert_transform(
        py: Python<'_>,
        object: &Object,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> BlResult<()> {
        let actual_location = object.location(py)?;
        let actual_rotation = object.rotation_euler(py)?;
        for (label, actual, expected) in [
            ("location", actual_location, location),
            ("rotation_euler", actual_rotation, rotation),
        ] {
            for (axis, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                assert!(
                    (actual - expected).abs() < 1.0e-5,
                    "{label}[{axis}] mismatch: got {actual}, expected {expected}"
                );
            }
        }
        Ok(())
    }

    fn data_identifier(py: Python<'_>, object: &Object) -> BlResult<String> {
        Ok(object
            .bind(py)
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "bl_rna"))?
            .getattr(intern!(py, "identifier"))?
            .extract()?)
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn render_animation_writes_the_configured_frame_range() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let scene = bpy::context::scene(py)?.expect("factory scene");

            // A camera is the only scene resource required for a tiny headless render.
            let camera = Object::new_camera(access, [0.0, 0.0, 5.0], [0.0; 3])?;
            scene.set_camera(py, Some(camera.clone_ref(py)))?;
            scene.set_render_resolution(access, 4, 4)?;
            scene.set_render_format(access, ImageFormatSettings_file_format::Png)?;
            scene.set_frame_range(access, 1, 2)?;
            scene.set_frame(access, 1)?;

            let output_dir = tempfile::tempdir()?;
            scene.set_render_filepath(access, &output_dir.path().join("animation"))?;

            // Directly exercise the uncovered public method rather than render_to_file, which
            // only covers the still-render path.
            scene.render_animation(access)?;

            let mut frames = fs::read_dir(output_dir.path())?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<io::Result<Vec<_>>>()?;
            frames.sort();
            let names = frames
                .iter()
                .map(|path| path.file_name().and_then(|name| name.to_str()))
                .collect::<Vec<_>>();
            assert_eq!(
                names,
                [Some("animation0001.png"), Some("animation0002.png")],
                "animation should write exactly frames 1 and 2"
            );
            for frame in frames {
                assert!(
                    fs::metadata(&frame)?.len() > 0,
                    "rendered frame is empty: {}",
                    frame.display()
                );
            }
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn scene_setters_reject_reversed_ranges_and_truncated_render_paths() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let scene = bpy::context::scene(py)?.expect("factory scene");

            scene.set_frame_range(access, 1, 250)?;
            let previous_range = (scene.frame_start(py)?, scene.frame_end(py)?);
            let error = scene
                .set_frame_range(access, 300, 200)
                .expect_err("reversed frame ranges must be rejected before mutation");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "reversed range must be rejected before any Blender mutation: {error:?}"
            );
            assert_eq!(
                (scene.frame_start(py)?, scene.frame_end(py)?),
                previous_range,
                "reversed range rejection must leave both frame properties unchanged"
            );
            scene.set_frame_range(access, 300, 400)?;
            assert_eq!(
                (scene.frame_start(py)?, scene.frame_end(py)?),
                (300, 400),
                "a valid ascending range must survive coupled setter ordering"
            );
            let error = scene
                .set_frame_range(access, 301, i32::MAX)
                .expect_err("Blender's frame limit must fail exact readback");
            assert!(
                matches!(error, BlError::PartialMutation { .. }),
                "a clamped second write must report partial mutation: {error:?}"
            );
            assert_eq!(
                (scene.frame_start(py)?, scene.frame_end(py)?),
                (300, 400),
                "failure after both native writes must restore the original frame pair"
            );

            let output_dir = tempfile::tempdir()?;
            let long_path = output_dir.path().join("x".repeat(10_000));
            let requested = long_path.to_str().expect("test path is UTF-8");
            let error = scene
                .render_to_file(access, &long_path)
                .expect_err("Blender filepath truncation must stop before render dispatch");
            assert!(
                error
                    .to_string()
                    .contains("render filepath readback mismatch"),
                "filepath readback error must identify the setter boundary: {error:?}"
            );
            let stored = scene.render(py)?.filepath(py)?;
            assert_ne!(
                stored, requested,
                "a truncated filepath must never be accepted as the render destination"
            );
            assert_eq!(
                fs::read_dir(output_dir.path())?.count(),
                0,
                "filepath rejection must not invoke a render that writes an output"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "a new text object keeps Blender's exact 1.0 default size"
    )]
    fn special_object_constructors_create_expected_datablocks() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let objects = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "objects"))?;
            let object_count = objects.len()?;
            let location = [1.0, -2.0, 3.0];
            let rotation = [0.1, 0.2, -0.3];

            let pointcloud = Object::new_pointcloud(access, location, rotation)?;
            assert_eq!(
                pointcloud.object_type(access)?,
                Object_type::Pointcloud,
                "point-cloud constructor should create a point-cloud object"
            );
            assert_eq!(data_identifier(py, &pointcloud)?, "PointCloud");
            let point_count = pointcloud
                .bind(py)
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "points"))?
                .len()?;
            assert!(
                point_count > 0,
                "point-cloud constructor should seed points"
            );
            assert_transform(py, &pointcloud, location, rotation)?;

            let text = Object::new_text(access, location, rotation)?;
            assert_eq!(
                text.object_type(access)?,
                Object_type::Font,
                "text constructor should create a font object"
            );
            assert_eq!(data_identifier(py, &text)?, "TextCurve");
            assert_transform(py, &text, location, rotation)?;
            let text_data = text.bind(py).getattr(intern!(py, "data"))?;
            text_data.setattr(intern!(py, "body"), "BLR")?;
            py.import(intern!(py, "bpy"))?
                .getattr(intern!(py, "context"))?
                .getattr(intern!(py, "view_layer"))?
                .call_method0(intern!(py, "update"))?;
            let text_size: f64 = text_data.getattr(intern!(py, "size"))?.extract()?;
            assert_eq!(
                text_size, 1.0,
                "text constructor must retain unit text size"
            );
            let dimensions: [f64; 3] = text
                .bind(py)
                .getattr(intern!(py, "dimensions"))?
                .extract()?;
            assert!(
                dimensions[0] > 0.0 && dimensions[1] > 0.0,
                "default text geometry should retain nonzero width and height, got {dimensions:?}"
            );

            let volume = Object::new_volume(access, location, rotation)?;
            assert_eq!(
                volume.object_type(access)?,
                Object_type::Volume,
                "volume constructor should create a volume object"
            );
            assert_eq!(data_identifier(py, &volume)?, "Volume");
            assert_transform(py, &volume, location, rotation)?;

            assert_eq!(
                objects.len()?,
                object_count + 3,
                "each special constructor should add one object"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario checks each view-layer mode in one sequence"
    )]
    fn view_layer_copy_and_empty_have_distinct_settings() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let scene = bpy::context::scene(py)?.expect("factory scene");
            let base = bpy::context::view_layer(py)?.expect("factory view layer");
            let initial_layers = scene.view_layers(py)?.len(py)?;
            let initial_pointers = scene
                .view_layers(py)?
                .iter(py)?
                .into_iter()
                .map(|layer| common::rna_pointer(layer.bind(py).as_any()))
                .collect::<BlResult<Vec<_>>>()?;
            base.set_use_pass_z(py, true)?;

            // Directly invoke both uncovered constructors. Blender makes each returned layer
            // active, so the context layer also proves that the operator delivered the result.
            let copied = ViewLayer::new_copy(access)?;
            let after_copy_pointers = scene
                .view_layers(py)?
                .iter(py)?
                .into_iter()
                .map(|layer| common::rna_pointer(layer.bind(py).as_any()))
                .collect::<BlResult<Vec<_>>>()?;
            assert_eq!(after_copy_pointers.len(), initial_layers + 1);
            assert_eq!(
                &after_copy_pointers[..initial_pointers.len()],
                initial_pointers.as_slice(),
                "COPY must preserve every pre-existing view-layer identity and its order"
            );
            assert!(
                copied.use_pass_z(py)?,
                "COPY should preserve source settings"
            );
            let active_after_copy = bpy::context::view_layer(py)?.expect("copied layer");
            assert_eq!(
                active_after_copy.name(py)?,
                copied.name(py)?,
                "COPY should leave the copied layer active"
            );
            assert_eq!(
                common::rna_pointer(active_after_copy.bind(py).as_any())?,
                common::rna_pointer(copied.bind(py).as_any())?,
                "COPY context handoff must retain the returned RNA layer"
            );

            let empty = ViewLayer::new_empty(access)?;
            let after_empty_pointers = scene
                .view_layers(py)?
                .iter(py)?
                .into_iter()
                .map(|layer| common::rna_pointer(layer.bind(py).as_any()))
                .collect::<BlResult<Vec<_>>>()?;
            assert_eq!(after_empty_pointers.len(), initial_layers + 2);
            assert_eq!(
                &after_empty_pointers[..initial_pointers.len()],
                initial_pointers.as_slice(),
                "EMPTY must preserve every pre-existing view-layer identity and its order"
            );
            assert_eq!(
                after_empty_pointers[initial_pointers.len()],
                common::rna_pointer(copied.bind(py).as_any())?,
                "EMPTY must append after the existing copied layer"
            );
            assert_eq!(
                after_empty_pointers[initial_pointers.len() + 1],
                common::rna_pointer(empty.bind(py).as_any())?,
                "EMPTY must return the appended layer identity"
            );
            assert!(
                !empty.use_pass_z(py)?,
                "EMPTY should use blank layer settings"
            );
            let active_after_empty = bpy::context::view_layer(py)?.expect("empty layer");
            assert_eq!(
                active_after_empty.name(py)?,
                empty.name(py)?,
                "EMPTY should leave the empty layer active"
            );
            assert_eq!(
                common::rna_pointer(active_after_empty.bind(py).as_any())?,
                common::rna_pointer(empty.bind(py).as_any())?,
                "EMPTY context handoff must retain the returned RNA layer"
            );

            empty.set_observation_passes(
                access,
                ViewLayerPasses {
                    depth: true,
                    normal: true,
                    object_index: true,
                },
            )?;
            assert_eq!(
                [
                    empty.use_pass_z(py)?,
                    empty.use_pass_normal(py)?,
                    empty.use_pass_object_index(py)?,
                ],
                [true, true, true],
                "observation pass setters must retain all requested flags"
            );
            empty.set_observation_passes(access, ViewLayerPasses::default())?;
            assert_eq!(
                [
                    empty.use_pass_z(py)?,
                    empty.use_pass_normal(py)?,
                    empty.use_pass_object_index(py)?,
                ],
                [false, false, false],
                "observation pass reset must read back all cleared flags"
            );
            Ok(())
        })
    }
}
