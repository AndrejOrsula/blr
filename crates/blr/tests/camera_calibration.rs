//! Owned camera calibration checks. Native cases run one per process in the Blender image.

use blr::result::BlResult;
use blr::types::{CameraCalibration, CameraProjectedPoint, CameraProjection};
use std::f64::consts::FRAC_1_SQRT_2;

type CalibrationMutationCase = (&'static str, fn(&mut CameraCalibration));

fn calibration(projection: CameraProjection) -> CameraCalibration {
    CameraCalibration {
        width: 80,
        height: 48,
        frame: 1,
        subframe: 0.0,
        clip_start: 0.1,
        clip_end: 100.0,
        world_to_camera: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        projection,
        camera_name: "Camera".to_owned(),
        resolution: [80, 48],
        resolution_percentage: 100,
        pixel_aspect: [1.0, 1.0],
        sensor_fit: "AUTO".to_owned(),
        lens: 50.0,
        lens_shift: [0.0, 0.0],
    }
}

#[test]
#[allow(
    clippy::float_cmp,
    reason = "identity-pose projections of these inputs are exact binary fractions"
)]
fn perspective_projection_uses_pixel_centers_and_reports_depth_membership() {
    let camera = calibration(CameraProjection::Perspective {
        fx: 40.0,
        fy: 24.0,
        cx: 39.5,
        cy: 23.5,
    });
    let center = camera
        .project_world_point([0.0, 0.0, -2.0])
        .expect("valid center point should project");
    assert_eq!(center.pixel, [39.5, 23.5]);
    assert_eq!(center.depth, 2.0);
    assert!(
        center.inside_image && center.inside_clip,
        "center point should be inside image and clip"
    );

    let left_top = camera
        .project_world_point([-1.0, 1.0, -1.0])
        .expect("valid left-top point should project");
    assert_eq!(left_top.pixel, [-0.5, -0.5]);
    assert!(
        left_top.inside_image,
        "left-top point should be in image bounds"
    );
    let beyond_clip = camera
        .project_world_point([0.0, 0.0, -101.0])
        .expect("valid point beyond the clip range should project");
    assert!(
        !beyond_clip.inside_clip,
        "far point should be outside clip range"
    );
    assert!(
        camera.project_world_point([0.0, 0.0, 0.0]).is_err(),
        "perspective projection should reject zero depth"
    );
}

#[test]
#[allow(
    clippy::float_cmp,
    reason = "orthographic projections of these inputs are exact binary fractions"
)]
fn orthographic_projection_is_depth_independent_and_rejects_nonfinite_inputs() {
    let camera = calibration(CameraProjection::Orthographic {
        scale_x: 40.0,
        scale_y: 24.0,
        cx: 39.5,
        cy: 23.5,
    });
    let near = camera
        .project_world_point([0.25, -0.5, -1.0])
        .expect("valid near orthographic point should project");
    let far = camera
        .project_world_point([0.25, -0.5, -20.0])
        .expect("valid far orthographic point should project");
    assert_eq!(near.pixel, far.pixel);
    assert_eq!(near.pixel, [49.5, 35.5]);
    assert_eq!(near.depth, 1.0);
    assert_eq!(far.depth, 20.0);
    assert!(
        near.inside_clip && far.inside_clip,
        "near and far orthographic points should be inside clip range"
    );
    assert!(
        camera.project_world_point([f64::NAN, 0.0, -1.0]).is_err(),
        "orthographic projection should reject nonfinite coordinates"
    );
    let behind = camera
        .project_world_point([0.0, 0.0, 1.0])
        .expect("valid point behind the orthographic camera should project");
    assert_eq!(behind.depth, -1.0);
    assert!(
        !behind.inside_clip,
        "behind point should be outside clip range"
    );

    let mut invalid = camera;
    invalid.projection = CameraProjection::Orthographic {
        scale_x: f64::INFINITY,
        scale_y: 1.0,
        cx: 0.0,
        cy: 0.0,
    };
    assert!(
        invalid.project_world_point([1.0, 0.0, -1.0]).is_err(),
        "orthographic projection should reject infinite scale"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the case table lists every invalid consumed calibration field in one place"
)]
fn projection_rejects_invalid_consumed_calibration_fields() {
    let cases: &[CalibrationMutationCase] = &[
        ("zero width", |camera| camera.width = 0),
        ("zero height", |camera| camera.height = 0),
        ("NaN clip start", |camera| camera.clip_start = f64::NAN),
        ("infinite clip start", |camera| {
            camera.clip_start = f64::INFINITY;
        }),
        ("zero clip start", |camera| camera.clip_start = 0.0),
        ("negative clip start", |camera| camera.clip_start = -0.1),
        ("NaN clip end", |camera| camera.clip_end = f64::NAN),
        ("infinite clip end", |camera| {
            camera.clip_end = f64::INFINITY;
        }),
        ("nonpositive clip end", |camera| camera.clip_end = 0.0),
        ("negative clip end", |camera| camera.clip_end = -1.0),
        ("inverted clip interval", |camera| camera.clip_end = 0.1),
        ("equal clip interval", |camera| {
            camera.clip_end = camera.clip_start;
        }),
        ("NaN perspective fx", |camera| {
            camera.projection = CameraProjection::Perspective {
                fx: f64::NAN,
                fy: 24.0,
                cx: 39.5,
                cy: 23.5,
            }
        }),
        ("infinite perspective fy", |camera| {
            camera.projection = CameraProjection::Perspective {
                fx: 40.0,
                fy: f64::INFINITY,
                cx: 39.5,
                cy: 23.5,
            }
        }),
        ("zero perspective focal length", |camera| {
            camera.projection = CameraProjection::Perspective {
                fx: 0.0,
                fy: 24.0,
                cx: 39.5,
                cy: 23.5,
            }
        }),
        ("negative perspective focal length", |camera| {
            camera.projection = CameraProjection::Perspective {
                fx: 40.0,
                fy: -24.0,
                cx: 39.5,
                cy: 23.5,
            }
        }),
        ("nonfinite perspective principal point", |camera| {
            camera.projection = CameraProjection::Perspective {
                fx: 40.0,
                fy: 24.0,
                cx: f64::NEG_INFINITY,
                cy: 23.5,
            }
        }),
        ("NaN orthographic scale", |camera| {
            camera.projection = CameraProjection::Orthographic {
                scale_x: f64::NAN,
                scale_y: 24.0,
                cx: 39.5,
                cy: 23.5,
            }
        }),
        ("zero orthographic scale", |camera| {
            camera.projection = CameraProjection::Orthographic {
                scale_x: 40.0,
                scale_y: 0.0,
                cx: 39.5,
                cy: 23.5,
            }
        }),
        ("negative orthographic scale", |camera| {
            camera.projection = CameraProjection::Orthographic {
                scale_x: -40.0,
                scale_y: 24.0,
                cx: 39.5,
                cy: 23.5,
            }
        }),
        ("nonfinite orthographic principal point", |camera| {
            camera.projection = CameraProjection::Orthographic {
                scale_x: 40.0,
                scale_y: 24.0,
                cx: 39.5,
                cy: f64::NAN,
            }
        }),
    ];

    for (label, invalidate) in cases {
        for projection in [
            CameraProjection::Perspective {
                fx: 40.0,
                fy: 24.0,
                cx: 39.5,
                cy: 23.5,
            },
            CameraProjection::Orthographic {
                scale_x: 40.0,
                scale_y: 24.0,
                cx: 39.5,
                cy: 23.5,
            },
        ] {
            let mut camera = calibration(projection);
            invalidate(&mut camera);
            assert!(
                camera.project_world_point([0.0, 0.0, -2.0]).is_err(),
                "accepted invalid calibration field: {label}"
            );
        }
    }
}

#[test]
fn projection_rejects_invalid_camera_transforms() {
    let cases: &[CalibrationMutationCase] = &[
        ("zero basis", |camera| {
            camera.world_to_camera = [[0.0; 4]; 4];
            camera.world_to_camera[3][3] = 1.0;
        }),
        ("singular basis", |camera| {
            camera.world_to_camera[2][2] = 0.0;
        }),
        ("nonfinite unused homogeneous row", |camera| {
            camera.world_to_camera[3][0] = f64::NAN;
        }),
        ("infinite unused homogeneous row", |camera| {
            camera.world_to_camera[3][0] = f64::INFINITY;
        }),
        ("nonaffine homogeneous row", |camera| {
            camera.world_to_camera[3][0] = 0.01;
        }),
        ("uniformly scaled basis", |camera| {
            for row in camera.world_to_camera.iter_mut().take(3) {
                for value in row.iter_mut().take(3) {
                    *value *= 2.0;
                }
            }
        }),
        ("nonuniformly scaled basis", |camera| {
            camera.world_to_camera[1][1] = 2.0;
        }),
        ("slightly scaled basis", |camera| {
            camera.world_to_camera[0][0] = 1.0 + 1e-10;
        }),
        ("sheared basis", |camera| {
            camera.world_to_camera[0][1] = 0.01;
        }),
        ("shear above constructor tolerance", |camera| {
            let shear = 1.0001e-6_f64;
            camera.world_to_camera[1][0] = shear;
            camera.world_to_camera[1][1] = (1.0 - shear * shear).sqrt();
        }),
    ];

    for (label, invalidate) in cases {
        let mut camera = calibration(CameraProjection::Orthographic {
            scale_x: 40.0,
            scale_y: 24.0,
            cx: 39.5,
            cy: 23.5,
        });
        invalidate(&mut camera);
        assert!(
            camera.project_world_point([0.0, 0.0, -2.0]).is_err(),
            "accepted invalid camera transform: {label}"
        );
    }
}

#[test]
#[allow(
    clippy::float_cmp,
    reason = "axis-aligned rigid transforms of these inputs project to exact binary fractions"
)]
fn projection_accepts_affine_rigid_transforms_and_constructor_tolerance() {
    let mut camera = calibration(CameraProjection::Orthographic {
        scale_x: 40.0,
        scale_y: 24.0,
        cx: 39.5,
        cy: 23.5,
    });

    camera.world_to_camera = [
        [1.0, 0.0, 0.0, -3.0],
        [0.0, 1.0, 0.0, -4.0],
        [0.0, 0.0, 1.0, -5.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let translated = camera
        .project_world_point([3.0, 4.0, 3.0])
        .expect("point under a rigid translation should project");
    assert_eq!(translated.pixel, [39.5, 23.5]);
    assert_eq!(translated.depth, 2.0);

    camera.world_to_camera = [
        [0.0, -1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let rotated = camera
        .project_world_point([1.0, 0.0, -2.0])
        .expect("point under a rigid rotation should project");
    assert_eq!(rotated.pixel, [39.5, -0.5]);
    assert_eq!(rotated.depth, 2.0);

    camera.world_to_camera = [
        [-1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let reflected = camera
        .project_world_point([1.0, 0.0, -2.0])
        .expect("point under a rigid reflection should project");
    assert_eq!(reflected.pixel, [-0.5, 23.5]);
    assert_eq!(reflected.depth, 2.0);

    // Rotate a source basis whose normalized column dot product is just below the constructor's
    // 1e-6 shear tolerance. Its inverse columns have small norm deviations; validation follows
    // the normalized source columns now stored as inverse rows.
    let half_shear = 0.4995e-6_f64;
    let diagonal = FRAC_1_SQRT_2;
    let source_columns = [
        [
            diagonal * (1.0 - half_shear),
            diagonal * (1.0 + half_shear),
            0.0,
        ],
        [
            diagonal * (half_shear - 1.0),
            diagonal * (half_shear + 1.0),
            0.0,
        ],
        [0.0, 0.0, 1.0],
    ];
    let normalized_columns = source_columns.map(|column| {
        let norm = column[0].hypot(column[1]).hypot(column[2]);
        column.map(|component| component / norm)
    });
    camera.world_to_camera = [
        [
            normalized_columns[0][0],
            normalized_columns[0][1],
            normalized_columns[0][2],
            0.0,
        ],
        [
            normalized_columns[1][0],
            normalized_columns[1][1],
            normalized_columns[1][2],
            0.0,
        ],
        [
            normalized_columns[2][0],
            normalized_columns[2][1],
            normalized_columns[2][2],
            0.0,
        ],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert!(
        camera.project_world_point([0.0, 0.0, -2.0]).is_ok(),
        "transform within constructor tolerance should project"
    );
}

#[test]
#[allow(
    clippy::float_cmp,
    reason = "limit-case projections land exactly on the -0.5 pixel origin and depth -1"
)]
fn projection_accepts_valid_limits_and_keeps_model_depth_behavior() {
    let mut perspective = calibration(CameraProjection::Perspective {
        fx: f64::MIN_POSITIVE,
        fy: f64::MIN_POSITIVE,
        cx: -0.5,
        cy: -0.5,
    });
    perspective.width = 1;
    perspective.height = 1;
    perspective.clip_start = f64::MIN_POSITIVE;
    perspective.clip_end = 1.0;
    let at_near_clip = perspective
        .project_world_point([0.0, 0.0, -perspective.clip_start])
        .expect("point at the near clip plane should project");
    assert_eq!(at_near_clip.pixel, [-0.5, -0.5]);
    assert!(
        at_near_clip.inside_image && at_near_clip.inside_clip,
        "near clip point should be inside image and clip"
    );
    let at_far_clip = perspective
        .project_world_point([0.0, 0.0, -perspective.clip_end])
        .expect("point at the far clip plane should project");
    assert!(
        at_far_clip.inside_image && at_far_clip.inside_clip,
        "far clip point should be inside image and clip"
    );
    assert!(
        perspective.project_world_point([0.0, 0.0, 0.0]).is_err(),
        "perspective projection should reject zero depth at limits"
    );

    let mut orthographic = calibration(CameraProjection::Orthographic {
        scale_x: f64::MIN_POSITIVE,
        scale_y: f64::MIN_POSITIVE,
        cx: -0.5,
        cy: -0.5,
    });
    orthographic.width = 1;
    orthographic.height = 1;
    orthographic.clip_start = f64::MIN_POSITIVE;
    orthographic.clip_end = 1.0;
    let behind = orthographic
        .project_world_point([0.0, 0.0, 1.0])
        .expect("valid point behind the orthographic camera should project");
    assert_eq!(behind.pixel, [-0.5, -0.5]);
    assert_eq!(behind.depth, -1.0);
    assert!(
        behind.inside_image,
        "behind point should remain inside image bounds"
    );
    assert!(
        !behind.inside_clip,
        "behind point should be outside clip range"
    );
}

#[test]
#[ignore = "requires a live bpy interpreter; run one-test-per-process in the Blender image"]
#[expect(
    clippy::too_many_lines,
    reason = "linear live-Blender oracle scenario reads clearest as one sequence"
)]
fn calibration_matches_blender_projection_oracle_across_camera_settings() -> BlResult<()> {
    use blr::blr_sys::PyObjectBase;
    use blr::bpy;
    use blr::error::BlError;
    use blr::project::BlendProject;
    use blr::runtime::BlenderSession;
    use blr::types::{CameraCalibration, CameraProjection, Object, ObjectExt, SceneExt};
    use pyo3::intern;
    use pyo3::prelude::{PyAnyMethods, Python};

    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let bpy = py.import(intern!(py, "bpy"))?;
        let camera_object = Object::try_new_camera(access, [0.0, 0.0, 4.0], [0.0; 3])?;
        let scene = bpy::context::scene(py)?
            .ok_or_else(|| BlError::ValueError("background context has no scene".to_owned()))?;
        scene.set_render_resolution(access, 80, 48)?;
        scene
            .bind(py)
            .getattr(intern!(py, "render"))?
            .setattr(intern!(py, "resolution_percentage"), 63)?;
        scene
            .bind(py)
            .getattr(intern!(py, "render"))?
            .setattr(intern!(py, "pixel_aspect_y"), 1.7)?;
        camera_object
            .bind(py)
            .setattr(intern!(py, "rotation_euler"), [0.13, -0.21, 0.08])?;
        let camera_data = camera_object.bind(py).getattr(intern!(py, "data"))?;

        for model in ["PERSP", "ORTHO"] {
            camera_data.setattr(intern!(py, "type"), model)?;
            camera_data.setattr(intern!(py, "shift_x"), 0.13)?;
            camera_data.setattr(intern!(py, "shift_y"), -0.08)?;
            let camera_scale = if model == "PERSP" {
                [1.7, 0.8, 2.2]
            } else {
                [-1.7, 0.8, 2.2]
            };
            camera_object
                .bind(py)
                .setattr(intern!(py, "scale"), camera_scale)?;
            let calibration = CameraCalibration::from_object(access, &camera_object, &scene)?;
            assert_eq!((calibration.width, calibration.height), (50, 30));
            assert_eq!(calibration.frame, 1);

            let oracle = py.import(intern!(py, "bpy_extras.object_utils"))?;
            let vector_type = py
                .import(intern!(py, "mathutils"))?
                .getattr(intern!(py, "Vector"))?;
            for point in [[0.0, 0.0, 0.0], [1.0, -0.4, -2.0], [-1.2, 0.8, 1.0]] {
                let projected = calibration.project_world_point(point);
                let projected = projected?;
                let native_point = vector_type.call1((point,))?;
                let native = oracle.call_method1(
                    intern!(py, "world_to_camera_view"),
                    (scene.bind(py), camera_object.bind(py), native_point),
                )?;
                let x = native.getattr(intern!(py, "x"))?.extract::<f64>()?
                    * f64::from(calibration.width)
                    - 0.5;
                let y = (1.0 - native.getattr(intern!(py, "y"))?.extract::<f64>()?)
                    * f64::from(calibration.height)
                    - 0.5;
                assert!(
                    (projected.pixel[0] - x).abs() < 1e-5,
                    "{model} point {point:?}: calibration x {} vs Blender x {x}",
                    projected.pixel[0]
                );
                assert!(
                    (projected.pixel[1] - y).abs() < 1e-5,
                    "{model} point {point:?}: calibration y {} vs Blender y {y}",
                    projected.pixel[1]
                );
            }

            if model == "PERSP" {
                assert!(
                    matches!(calibration.projection, CameraProjection::Perspective { .. }),
                    "perspective camera should use perspective projection"
                );
            } else {
                assert!(
                    matches!(
                        calibration.projection,
                        CameraProjection::Orthographic { .. }
                    ),
                    "orthographic camera should use orthographic projection"
                );
            }
        }

        camera_data.setattr(intern!(py, "type"), "PANO")?;
        assert!(
            CameraCalibration::from_object(access, &camera_object, &scene).is_err(),
            "panoramic camera should be rejected"
        );

        camera_data.setattr(intern!(py, "type"), "PERSP")?;
        let render = scene.bind(py).getattr(intern!(py, "render"))?;
        render.setattr(intern!(py, "resolution_percentage"), 0)?;
        assert!(
            CameraCalibration::from_object(access, &camera_object, &scene).is_err(),
            "zero render resolution should be rejected"
        );
        render.setattr(intern!(py, "resolution_percentage"), 63)?;
        render.setattr(intern!(py, "use_border"), true)?;
        assert!(
            CameraCalibration::from_object(access, &camera_object, &scene).is_err(),
            "render border should be rejected"
        );
        render.setattr(intern!(py, "use_border"), false)?;

        camera_object
            .bind(py)
            .setattr(intern!(py, "scale"), [1.0, 0.0, 1.0])?;
        assert!(
            CameraCalibration::from_object(access, &camera_object, &scene).is_err(),
            "zero camera scale should be rejected"
        );

        camera_object
            .bind(py)
            .setattr(intern!(py, "scale"), [1.0; 3])?;
        let parent = Object::try_new_empty(access, [0.0; 3], [0.0; 3])?;
        parent
            .bind(py)
            .setattr(intern!(py, "scale"), [2.0, 1.0, 1.0])?;
        camera_object
            .bind(py)
            .setattr(intern!(py, "parent"), parent.bind(py))?;
        camera_object
            .bind(py)
            .setattr(intern!(py, "rotation_euler"), [0.0, 0.0, 0.4])?;
        assert!(
            CameraCalibration::from_object(access, &camera_object, &scene).is_err(),
            "parented camera with nonuniform scale should be rejected"
        );

        let scene_objects = scene
            .bind(py)
            .getattr(intern!(py, "collection"))?
            .getattr(intern!(py, "objects"))?;
        scene_objects.call_method1(intern!(py, "unlink"), (camera_object.bind(py),))?;
        let foreign_scene = bpy
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "scenes"))?
            .call_method1(intern!(py, "new"), ("CameraCalibrationForeign",))?;
        foreign_scene
            .getattr(intern!(py, "collection"))?
            .getattr(intern!(py, "objects"))?
            .call_method1(intern!(py, "link"), (camera_object.bind(py),))?;
        assert!(
            CameraCalibration::from_object(access, &camera_object, &scene).is_err(),
            "camera outside the scene should be rejected"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy interpreter; run one-test-per-process in the Blender image"]
fn invalid_calibration_requests_preserve_evaluated_mesh_reservations() -> BlResult<()> {
    use blr::MeshGeometryExt;

    use blr::blr_sys::PyObjectBase;
    use blr::bpy;
    use blr::error::BlError;
    use blr::project::BlendProject;
    use blr::runtime::BlenderSession;
    use blr::types::{
        CameraCalibration, MeshCoordinateSpace, MeshSnapshotOptions, MeshSnapshotSource, Object,
        ObjectExt, ObjectPrimitivesExt, PrimitiveUvs, SceneExt,
    };
    use pyo3::intern;
    use pyo3::prelude::{PyAnyMethods, Python};

    Python::initialize();
    Python::try_attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        let access = session.access(py)?;
        let scene = bpy::context::scene(py)?
            .ok_or_else(|| BlError::ValueError("background context has no scene".to_owned()))?;
        scene.set_render_resolution(access, 80, 48)?;
        let mesh = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0; 3],
            [0.0; 3],
            [1.0; 3],
        )?;
        let camera = Object::try_new_camera(access, [0.0, 0.0, 4.0], [0.0; 3])?;
        let depsgraph = bpy::evaluated_depsgraph_get(py)?;
        let mut held = mesh.evaluated_mesh(access, &depsgraph)?;
        let context = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "context"))?;
        let active_before = context
            .getattr(intern!(py, "view_layer"))?
            .getattr(intern!(py, "objects"))?
            .getattr(intern!(py, "active"))?;

        assert!(
            CameraCalibration::from_object(access, &mesh, &scene).is_err(),
            "mesh object should be rejected as a camera"
        );
        assert_eq!(held.positions(access)?.len(), 8);
        assert!(
            active_before.is(context
                .getattr(intern!(py, "view_layer"))?
                .getattr(intern!(py, "objects"))?
                .getattr(intern!(py, "active"))?),
            "rejected calibration should preserve active object"
        );

        let render = scene.bind(py).getattr(intern!(py, "render"))?;
        let original_percentage = render.getattr(intern!(py, "resolution_percentage"))?;
        render.setattr(intern!(py, "resolution_percentage"), 0)?;
        assert!(
            CameraCalibration::from_object(access, &camera, &scene).is_err(),
            "zero render resolution should be rejected"
        );
        assert_eq!(held.positions(access)?.len(), 8);
        render.setattr(intern!(py, "resolution_percentage"), original_percentage)?;

        render.setattr(intern!(py, "use_border"), true)?;
        assert!(
            CameraCalibration::from_object(access, &camera, &scene).is_err(),
            "render border should be rejected"
        );
        assert_eq!(held.positions(access)?.len(), 8);
        render.setattr(intern!(py, "use_border"), false)?;
        held.close(access)?;

        let valid = CameraCalibration::from_object(access, &camera, &scene)?;
        assert!(
            valid.width > 0 && valid.height > 0,
            "valid calibration should have positive dimensions"
        );
        let snapshot = mesh.mesh_snapshot(
            access,
            MeshSnapshotSource::Original,
            MeshCoordinateSpace::World,
            &MeshSnapshotOptions::default(),
        )?;
        assert_eq!(snapshot.positions.len(), 8);
        Ok(())
    })
    .expect("live Blender interpreter should attach")
}

// Compile-time assertion that the owned projection result stays plain Rust data.
const _: Option<CameraProjectedPoint> = None;
