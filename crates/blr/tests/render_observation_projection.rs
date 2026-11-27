//! Native checks that camera projections match rendered pass pixels. Run each ignored test in a fresh Blender process.

use blr::blr_sys::PyObjectBase;
use blr::observation::{ObservationPasses, RenderObservationOptions};
use blr::types::scene::Scene;
use blr::{BlResult, BlendProject, BlenderSession, Object, PrimitiveUvs, bpy};
use pyo3::intern;
use pyo3::prelude::Python;
use pyo3::types::PyAnyMethods;
use std::f64::consts::FRAC_PI_2;

const WIDTH: u32 = 48;
const HEIGHT: u32 = 32;
const PIXELS: usize = (WIDTH * HEIGHT) as usize;

fn prepare_cpu_scene(py: Python<'_>) -> BlResult<(BlenderSession, BlendProject, Scene)> {
    use blr::types::SceneExt;

    let session = BlenderSession::from_attached(py)?;
    let access = session.access(py)?;
    let project = BlendProject::empty(&session)?;
    let scene = bpy::context::scene(py)?.expect("current scene");
    scene.set_render_engine(access, "CYCLES")?;
    scene.set_render_resolution(access, WIDTH, HEIGHT)?;

    let render = scene.bind(py).getattr(intern!(py, "render"))?;
    render.setattr(intern!(py, "resolution_percentage"), 100)?;
    render.setattr(intern!(py, "pixel_aspect_x"), 1.0)?;
    render.setattr(intern!(py, "pixel_aspect_y"), 1.5)?;

    let cycles = scene.bind(py).getattr(intern!(py, "cycles"))?;
    cycles.setattr(intern!(py, "device"), "CPU")?;
    cycles.setattr(intern!(py, "samples"), 1)?;
    cycles.setattr(intern!(py, "seed"), 7)?;
    cycles.setattr(intern!(py, "use_denoising"), false)?;
    Ok((session, project, scene))
}

fn add_projection_target(
    py: Python<'_>,
    session: &BlenderSession,
    scene: &Scene,
    camera_type: &str,
) -> BlResult<()> {
    use blr::raw::blr_sys::bpy::types::SceneMethods;
    use blr::types::{ObjectExt, ObjectPrimitivesExt};

    let access = session.access(py)?;
    let cube = Object::try_new_mesh_primitive_cube(
        access,
        2.0,
        PrimitiveUvs::Generate,
        [0.0; 3],
        [0.0; 3],
        [1.0; 3],
    )?;
    cube.bind(py).setattr(intern!(py, "pass_index"), 23)?;

    let camera = Object::try_new_camera(access, [0.0, -6.0, 0.0], [FRAC_PI_2, 0.0, 0.0])?;
    let camera_data = camera.bind(py).getattr(intern!(py, "data"))?;
    camera_data.setattr(intern!(py, "type"), camera_type)?;
    camera_data.setattr(intern!(py, "shift_x"), 0.13)?;
    camera_data.setattr(intern!(py, "shift_y"), -0.08)?;
    if camera_type == "ORTHO" {
        camera_data.setattr(intern!(py, "ortho_scale"), 4.0)?;
    }
    scene.set_camera(py, Some(camera))?;
    Ok(())
}

#[allow(
    clippy::float_cmp,
    reason = "the pixel aspect is set from exact literals and read back unchanged"
)]
fn projection_pixel_matches_passes(camera_type: &str) -> BlResult<()> {
    use blr::types::SceneExt;

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, _project, scene) = prepare_cpu_scene(py)?;
        add_projection_target(py, &session, &scene, camera_type)?;
        let access = session.access(py)?;
        let observation = scene.render_observation(
            access,
            &RenderObservationOptions {
                passes: ObservationPasses {
                    color: false,
                    depth: true,
                    normal: false,
                    object_index: true,
                },
                max_pixels: PIXELS,
            },
        )?;

        assert_eq!(
            (observation.camera.width, observation.camera.height),
            (WIDTH, HEIGHT),
            "camera dimensions must match the requested render resolution"
        );
        assert_eq!(
            observation.camera.pixel_aspect,
            [1.0, 1.5],
            "camera pixel aspect must match the configured render aspect"
        );
        assert!(
            observation.camera.lens_shift[0].abs() > 0.1,
            "{camera_type} camera horizontal lens shift was not retained: {:?}",
            observation.camera.lens_shift
        );
        assert!(
            observation.camera.lens_shift[1].abs() > 0.05,
            "{camera_type} camera vertical lens shift was not retained: {:?}",
            observation.camera.lens_shift
        );

        let world_point = [0.25, -1.0, 0.25];
        let projected = observation.camera.project_world_point(world_point)?;
        assert!(
            projected.inside_image && projected.inside_clip,
            "{projected:?}"
        );
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "`inside_image` is asserted, so the rounded pixel is a small unsigned index"
        )]
        let x = projected.pixel[0].round() as usize;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "`inside_image` is asserted, so the rounded pixel is a small unsigned index"
        )]
        let y = projected.pixel[1].round() as usize;
        let indices = observation
            .object_indices
            .as_ref()
            .expect("object-index buffer");
        let depths = observation.depth.as_ref().expect("depth buffer");
        assert_eq!(
            indices.len(),
            PIXELS,
            "object-index buffer must contain one value per pixel"
        );
        assert_eq!(
            depths.len(),
            PIXELS,
            "depth buffer must contain one value per pixel"
        );

        let mut matching_pixel = None;
        for row in y.saturating_sub(1)..=(y + 1).min(HEIGHT as usize - 1) {
            for column in x.saturating_sub(1)..=(x + 1).min(WIDTH as usize - 1) {
                let offset = row * WIDTH as usize + column;
                if indices[offset] == 23 {
                    matching_pixel = Some(offset);
                }
            }
        }
        let offset = matching_pixel.expect("projected point falls on target object-index pixels");
        assert!(
            (f64::from(depths[offset]) - projected.depth).abs() < 0.2,
            "{camera_type} depth at projected pixel: pass {}, calibration {}",
            depths[offset],
            projected.depth
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires Blender 5.3.0 Cycles CPU; run in an isolated native test process"]
fn shifted_perspective_projection_matches_rendered_index_and_depth_pixels() -> BlResult<()> {
    projection_pixel_matches_passes("PERSP")
}

#[test]
#[ignore = "requires Blender 5.3.0 Cycles CPU; run in an isolated native test process"]
fn shifted_orthographic_projection_matches_rendered_index_and_depth_pixels() -> BlResult<()> {
    projection_pixel_matches_passes("ORTHO")
}

#[test]
#[ignore = "requires Blender 5.3.0 Cycles CPU; run in an isolated native test process"]
#[expect(
    clippy::float_cmp,
    reason = "Blender fills empty-scene passes with exact documented background constants"
)]
fn empty_scene_returns_documented_background_pass_values() -> BlResult<()> {
    use blr::raw::blr_sys::bpy::types::SceneMethods;
    use blr::types::{ObjectExt, SceneExt};

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let (session, _project, scene) = prepare_cpu_scene(py)?;
        let access = session.access(py)?;
        let camera = Object::try_new_camera(access, [0.0, -6.0, 0.0], [FRAC_PI_2, 0.0, 0.0])?;
        scene.set_camera(py, Some(camera))?;

        let observation = scene.render_observation(
            access,
            &RenderObservationOptions {
                passes: ObservationPasses {
                    color: false,
                    depth: true,
                    normal: true,
                    object_index: true,
                },
                max_pixels: PIXELS,
            },
        )?;
        let depth = observation.depth.as_ref().expect("depth buffer");
        let normals = observation.normals.as_ref().expect("normal buffer");
        let indices = observation
            .object_indices
            .as_ref()
            .expect("object-index buffer");
        assert_eq!(depth.len(), PIXELS);
        assert_eq!(normals.len(), PIXELS);
        assert_eq!(indices.len(), PIXELS);
        let unexpected_depth = depth
            .iter()
            .enumerate()
            .find(|(_, value)| **value != 1.0e10);
        assert!(
            unexpected_depth.is_none(),
            "empty-scene depth should use the documented background value 1.0e10; first mismatch: {unexpected_depth:?}"
        );
        let unexpected_normal = normals
            .iter()
            .enumerate()
            .find(|(_, normal)| **normal != [0.0; 3]);
        assert!(
            unexpected_normal.is_none(),
            "empty-scene normals should use the documented background value [0.0; 3]; first mismatch: {unexpected_normal:?}"
        );
        let unexpected_index = indices.iter().enumerate().find(|(_, index)| **index != 0);
        assert!(
            unexpected_index.is_none(),
            "empty-scene object indices should be zero; first mismatch: {unexpected_index:?}"
        );
        Ok(())
    })
}
