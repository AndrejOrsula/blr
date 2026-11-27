//! Native E08 test for rendered pass-buffer values. Run this ignored test in the pinned Blender process.

use blr::observation::{ObservationPasses, RenderObservationOptions};
use blr::prelude::PyObjectBase;
use blr::raw::blr_sys::bpy::types::{SceneMethods, ViewLayerMethods};
use blr::{
    BlError, BlResult, BlendProject, BlenderSession, Object, ObjectExt, ObjectPrimitivesExt,
    PrimitiveUvs, SceneExt, ViewLayerExt, ViewLayerPasses, bpy,
};
use pyo3::intern;
use pyo3::prelude::Python;
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
use std::f64::consts::FRAC_PI_2;

#[test]
#[ignore = "requires Blender 5.3.0 Cycles CPU; run in an isolated native test process"]
#[expect(
    clippy::too_many_lines,
    reason = "linear live-Blender oracle configures, renders and checks every pass in one sequence"
)]
fn selective_observation_decodes_four_passes_and_restores_scene_state() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let _project = BlendProject::empty(&session)?;
        let scene = bpy::context::scene(py)?.expect("current scene");
        let original_group = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "node_groups"))?
            .call_method1(intern!(py, "new"), ("E08 original", "CompositorNodeTree"))?;
        scene
            .bind(py)
            .setattr(intern!(py, "compositing_node_group"), &original_group)?;
        let original_group_pointer = original_group
            .call_method0(intern!(py, "as_pointer"))?
            .extract::<usize>()?;
        let view_layer = bpy::context::view_layer(py)?.expect("current view layer");
        view_layer.set_observation_passes(
            access,
            ViewLayerPasses {
                depth: true,
                normal: false,
                object_index: true,
            },
        )?;
        let original_passes = [
            view_layer.use_pass_z(py)?,
            view_layer.use_pass_normal(py)?,
            view_layer.use_pass_object_index(py)?,
        ];
        assert!(
            matches!(
                scene.render_observation(access, &RenderObservationOptions::default()),
                Err(BlError::ValueError(message)) if message.contains("active scene camera")
            ),
            "rendering without an active camera must return a value error"
        );
        assert_eq!(
            scene
                .bind(py)
                .getattr(intern!(py, "compositing_node_group"))?
                .call_method0(intern!(py, "as_pointer"))?
                .extract::<usize>()?,
            original_group_pointer
        );
        assert_eq!(
            [
                view_layer.use_pass_z(py)?,
                view_layer.use_pass_normal(py)?,
                view_layer.use_pass_object_index(py)?
            ],
            original_passes
        );

        scene.set_render_engine(access, "CYCLES")?;
        let render = scene.bind(py).getattr(intern!(py, "render"))?;
        let original_filepath = "//e08-observation-sentinel";
        render.setattr(intern!(py, "filepath"), original_filepath)?;
        render.setattr(intern!(py, "use_compositing"), false)?;
        render.setattr(intern!(py, "resolution_x"), 48)?;
        render.setattr(intern!(py, "resolution_y"), 32)?;
        render.setattr(intern!(py, "resolution_percentage"), 100)?;
        let cycles = scene.bind(py).getattr(intern!(py, "cycles"))?;
        cycles.setattr(intern!(py, "device"), "CPU")?;
        cycles.setattr(intern!(py, "samples"), 4)?;
        cycles.setattr(intern!(py, "seed"), 7)?;
        cycles.setattr(intern!(py, "use_denoising"), false)?;
        let cube = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        cube.bind(py).setattr(intern!(py, "pass_index"), 7)?;
        let off_axis = Object::try_new_mesh_primitive_cube(
            access,
            0.8,
            PrimitiveUvs::Generate,
            [1.5, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
        )?;
        off_axis.bind(py).setattr(intern!(py, "pass_index"), 9)?;
        let keyframe_kwargs = PyDict::new(py);
        off_axis
            .bind(py)
            .setattr(intern!(py, "location"), (2.0, 0.0, 0.0))?;
        keyframe_kwargs.set_item(intern!(py, "frame"), 1)?;
        off_axis.bind(py).call_method(
            intern!(py, "keyframe_insert"),
            ("location",),
            Some(&keyframe_kwargs),
        )?;
        off_axis
            .bind(py)
            .setattr(intern!(py, "location"), (1.5, 0.0, 0.0))?;
        keyframe_kwargs.set_item(intern!(py, "frame"), 3)?;
        off_axis.bind(py).call_method(
            intern!(py, "keyframe_insert"),
            ("location",),
            Some(&keyframe_kwargs),
        )?;
        let camera = Object::try_new_camera(access, [0.0, -6.0, 0.0], [FRAC_PI_2, 0.0, 0.0])?;
        scene.set_camera(py, Some(camera))?;
        scene.set_frame(access, 1)?;
        scene.set_frame(access, 3)?;

        let observation = scene.render_observation(
            access,
            &RenderObservationOptions {
                passes: ObservationPasses {
                    color: true,
                    depth: true,
                    normal: true,
                    object_index: true,
                },
                max_pixels: 48 * 32,
            },
        )?;
        assert_eq!(
            [observation.camera.width, observation.camera.height],
            [48, 32]
        );
        assert_eq!(observation.camera.frame, 3);
        assert_eq!(observation.render_settings.samples, 4);
        let pixels = 48 * 32;
        assert_eq!(observation.color.as_ref().expect("color").len(), pixels);
        assert_eq!(observation.depth.as_ref().expect("depth").len(), pixels);
        assert_eq!(observation.normals.as_ref().expect("normal").len(), pixels);
        let indices = observation.object_indices.as_ref().expect("object indices");
        assert_eq!(indices.len(), pixels);
        assert!(
            indices.contains(&7) && indices.contains(&9),
            "both assigned indices must occur"
        );
        let center = (observation.camera.height / 2 * observation.camera.width
            + observation.camera.width / 2) as usize;
        assert!(
            (observation.depth.as_ref().expect("depth")[center] - 5.5).abs() < 0.2,
            "center depth must match the expected camera distance"
        );
        assert!(
            observation.normals.as_ref().expect("normal")[center][1] < -0.9,
            "center normal must face toward the camera"
        );
        let projected = observation.camera.project_world_point([1.5, 0.0, 0.0])?;
        assert!(
            projected.inside_image
                && projected.pixel[0] > f64::from(observation.camera.width) / 2.0,
            "projected off-axis point must lie right of image center"
        );
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the pixel was asserted inside the image and right of centre, so x is an index"
        )]
        let x = projected.pixel[0].round() as usize;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "`inside_image` bounds y to [-0.5, height - 0.5]; a -0.5 edge saturates to 0"
        )]
        let y = projected.pixel[1].round() as usize;
        let mut found_off_axis = false;
        for row in y.saturating_sub(2)..=(y + 2).min(observation.camera.height as usize - 1) {
            for column in x.saturating_sub(2)..=(x + 2).min(observation.camera.width as usize - 1) {
                found_off_axis |= indices[row * observation.camera.width as usize + column] == 9;
            }
        }
        assert!(
            found_off_axis,
            "projected off-axis point must land on the assigned object-index pixels"
        );
        assert!(
            observation
                .object_index_mapping
                .iter()
                .any(|entry| entry.index == 7 && entry.object_name == "Cube"),
            "object index mapping must identify the cube at index seven"
        );
        assert!(
            observation
                .object_index_mapping
                .iter()
                .any(|entry| entry.index == 9),
            "object index mapping must include the off-axis object at index nine"
        );

        let current_group = scene
            .bind(py)
            .getattr(intern!(py, "compositing_node_group"))?;
        assert_eq!(
            current_group
                .call_method0(intern!(py, "as_pointer"))?
                .extract::<usize>()?,
            original_group_pointer
        );
        assert_eq!(
            [
                view_layer.use_pass_z(py)?,
                view_layer.use_pass_normal(py)?,
                view_layer.use_pass_object_index(py)?
            ],
            original_passes
        );
        assert_eq!(
            render
                .getattr(intern!(py, "filepath"))?
                .extract::<String>()?,
            original_filepath
        );
        assert!(
            !render
                .getattr(intern!(py, "use_compositing"))?
                .extract::<bool>()?,
            "rendering must restore the original compositing setting"
        );
        assert_eq!(
            scene
                .bind(py)
                .getattr(intern!(py, "frame_current"))?
                .extract::<i32>()?,
            3
        );
        assert!(
            matches!(
                scene.render_observation(
                    access,
                    &RenderObservationOptions {
                        passes: ObservationPasses {
                            color: false,
                            depth: false,
                            normal: false,
                            object_index: false
                        },
                        max_pixels: 1
                    }
                ),
                Err(BlError::ValueError(_))
            ),
            "requesting no observation passes must return a value error"
        );
        Ok(())
    })
}
