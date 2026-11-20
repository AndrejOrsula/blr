//! Ergonomics for the generated [`Camera`] data-block newtype — paired-axis intrinsic combos.
//!
//! Most camera intrinsics are single generated setters on [`CameraMethods`] (`set_lens`,
//! `set_angle`, `set_type`, ...), so this trait only adds the paired-axis combos that would
//! otherwise need two calls. Obtain a [`Camera`] from a camera object via
//! [`ObjectExt::camera_data`](super::object::ObjectExt::camera_data).
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::runtime::SessionAccess;
use crate::types::{Object, Scene};
use crate::utils::transaction;
use blr_sys::PyObjectBase;
use pyo3::types::{PyAny, PyAnyMethods, PyDict};
use pyo3::{Bound, intern};

// Re-exported (publicly) so callers can name the type / enum and reach the generated intrinsic
// setters via `blr::types::*` without importing from `blr_sys`; the `pub use` of `CameraMethods`
// also brings its setters into scope for the combos below.
use crate::bpy;
use crate::types::objects::mesh_geometry;
use crate::utils::python_helpers;
pub use blr_sys::bpy::types::{Camera, Camera_type, CameraMethods};
use std::array;

/// Ergonomic extension methods for the generated [`Camera`] data-block newtype.
pub trait CameraExt: Sized {
    /// Sets `clip_start`, then `clip_end`.
    ///
    /// Each dispatched assignment invalidates evaluated-mesh reservations.
    ///
    /// # Errors
    ///
    /// A failure after an assignment is dispatched is reported as
    /// [`crate::BlError::PartialMutation`] with the count of preceding successful assignments;
    /// earlier values remain assigned and are not rolled back. A leading fence failure before the
    /// first assignment is returned as an ordinary error.
    fn set_clip(&self, access: SessionAccess<'_, '_>, start: f64, end: f64) -> Result<()>;
    /// Sets `sensor_width`, then `sensor_height`, in millimetres.
    ///
    /// Each dispatched assignment invalidates evaluated-mesh reservations.
    ///
    /// # Errors
    ///
    /// A failure after an assignment is dispatched is reported as
    /// [`crate::BlError::PartialMutation`] with the count of preceding successful assignments;
    /// earlier values remain assigned and are not rolled back. A leading fence failure before the
    /// first assignment is returned as an ordinary error.
    fn set_sensor(&self, access: SessionAccess<'_, '_>, width: f64, height: f64) -> Result<()>;
}

impl CameraExt for Camera {
    fn set_clip(&self, access: SessionAccess<'_, '_>, start: f64, end: f64) -> Result<()> {
        let py = access.checked_python()?;
        transaction::run("Camera::set_clip", |runner| {
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| self.set_clip_start(py, start))
            })?;
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| self.set_clip_end(py, end))
            })?;
            Ok(())
        })
    }

    fn set_sensor(&self, access: SessionAccess<'_, '_>, width: f64, height: f64) -> Result<()> {
        let py = access.checked_python()?;
        transaction::run("Camera::set_sensor", |runner| {
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| self.set_sensor_width(py, width))
            })?;
            runner.irreversible_dispatch(|| {
                mesh_geometry::fenced_outcome(|| self.set_sensor_height(py, height))
            })?;
            Ok(())
        })
    }
}

/// Projection model and pixel-space parameters copied from one evaluated Blender camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CameraProjection {
    /// Perspective focal lengths and principal point, all in pixels.
    Perspective {
        /// Horizontal focal length in pixels.
        fx: f64,
        /// Vertical focal length in pixels.
        fy: f64,
        /// Principal point x coordinate in pixels.
        cx: f64,
        /// Principal point y coordinate in pixels.
        cy: f64,
    },
    /// Orthographic pixel density and principal point. Scale is pixels per scene unit.
    Orthographic {
        /// Horizontal pixels per scene unit.
        scale_x: f64,
        /// Vertical pixels per scene unit.
        scale_y: f64,
        /// Principal point x coordinate in pixels.
        cx: f64,
        /// Principal point y coordinate in pixels.
        cy: f64,
    },
}

/// One projected world-space point, with image and clipping membership reported separately.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct CameraProjectedPoint {
    /// Pixel coordinates with top-left origin and integer pixel centers.
    pub pixel: [f64; 2],
    /// Signed distance along the camera's -Z axis, in scene units.
    ///
    /// Points in front of the camera have positive depth; points behind it have negative depth.
    /// Perspective projection rejects points at or behind the camera, while orthographic
    /// projection can return negative depth for points behind it.
    pub depth: f64,
    /// Whether the point falls within the image's outer boundary (`-0.5 .. size-0.5`).
    pub inside_image: bool,
    /// Whether depth is within the camera's inclusive near/far clipping interval.
    pub inside_clip: bool,
}

/// Owned calibration copied from a camera evaluated in one scene and document epoch.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraCalibration {
    /// Render width after integer percentage truncation.
    pub width: u32,
    /// Render height after integer percentage truncation.
    pub height: u32,
    /// Scene frame used for dependency-graph evaluation.
    pub frame: i32,
    /// Scene subframe used for dependency-graph evaluation.
    pub subframe: f64,
    /// Inclusive near clip distance.
    pub clip_start: f64,
    /// Inclusive far clip distance.
    pub clip_end: f64,
    /// Inverse evaluated camera transform, row-major and multiplying column vectors.
    pub world_to_camera: [[f64; 4]; 4],
    /// Pixel projection derived from Blender's scene-aware evaluated view frame.
    pub projection: CameraProjection,
    /// Camera datablock name.
    pub camera_name: String,
    /// Original integer render settings before percentage scaling.
    pub resolution: [u32; 2],
    /// Integer render percentage used to derive `width` and `height`.
    pub resolution_percentage: u32,
    /// Horizontal and vertical pixel aspect values.
    pub pixel_aspect: [f64; 2],
    /// Blender camera sensor fit identifier.
    pub sensor_fit: String,
    /// Lens in millimetres.
    pub lens: f64,
    /// Horizontal and vertical camera lens shifts.
    pub lens_shift: [f64; 2],
}

impl CameraCalibration {
    /// Validates static inputs, synchronizes the current view layer, then copies calibration for
    /// `object` in `scene`.
    ///
    /// `scene` must be the exact current context scene, and `object` must be linked into it.
    /// The evaluated camera transform and `view_frame(scene)` are read only after
    /// `view_layer.update()`. Non-camera inputs and invalid render dimensions/borders are rejected
    /// before that update. The update invalidates
    /// outstanding evaluated-mesh reservations even when Blender reports an update error.
    /// Panoramic cameras, render borders, invalid dimensions, nonfinite/singular transforms and
    /// sheared camera bases are rejected. A basis is treated as sheared when the absolute dot
    /// product of any pair of normalized columns exceeds `1e-6`. Camera scale is removed column
    /// by column.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before the update if `scene` is not the current context
    /// scene, `object` is not a camera linked into it, the scaled render dimensions overflow or
    /// are zero, a render border is enabled, the pixel aspect is not positive and finite, or the
    /// subframe is not finite. After the update it returns [`BlError::ValueError`] for an invalid
    /// clip interval, nonfinite lens or shift, a malformed or degenerate view frame, a
    /// non-perspective, non-orthographic camera type, or a nonfinite, non-affine, singular or
    /// sheared world matrix, and [`BlError::StaleDocument`] if the document changed during the
    /// update. Document-epoch lookup failures and Python errors from reads, `view_layer.update()`
    /// and `view_frame` are propagated.
    #[expect(
        clippy::too_many_lines,
        reason = "validation must run in this order around the single view-layer update"
    )]
    pub fn from_object(
        access: SessionAccess<'_, '_>,
        object: &Object,
        scene: &Scene,
    ) -> Result<Self> {
        use pyo3::types::PyDictMethods;

        let py = access.checked_python()?;
        let epoch = runtime::current_document_epoch()?;
        let (width, height, resolution, resolution_percentage, pixel_aspect, frame, subframe) = {
            let bpy = py.import(intern!(py, "bpy"))?;
            let context = bpy.getattr(intern!(py, "context"))?;
            let current_scene = context.getattr(intern!(py, "scene"))?;
            if python_helpers::rna_pointer(&current_scene)?
                != python_helpers::rna_pointer(scene.bind(py))?
            {
                return Err(BlError::ValueError(
                    "camera calibration scene must be the current context scene".to_owned(),
                ));
            }
            let object_value = object.bind(py);
            let object_type: String = object_value.getattr(intern!(py, "type"))?.extract()?;
            if object_type != "CAMERA" {
                return Err(BlError::ValueError(
                    "camera calibration requires a camera object".to_owned(),
                ));
            }
            let object_pointer = python_helpers::rna_pointer(object_value)?;
            let scene_objects = scene.bind(py).getattr(intern!(py, "objects"))?;
            let mut belongs_to_scene = false;
            for candidate in scene_objects.try_iter()? {
                if python_helpers::rna_pointer(&candidate?)? == object_pointer {
                    belongs_to_scene = true;
                    break;
                }
            }
            if !belongs_to_scene {
                return Err(BlError::ValueError(
                    "camera object must belong to the current scene".to_owned(),
                ));
            }

            // These scene/render inputs are directly inspectable without evaluating the camera.
            // Reject invalid dimensions and unsupported borders before update invalidates meshes.
            let scene_value = scene.bind(py);
            let render = scene_value.getattr(intern!(py, "render"))?;
            let resolution = [
                render
                    .getattr(intern!(py, "resolution_x"))?
                    .extract::<u32>()?,
                render
                    .getattr(intern!(py, "resolution_y"))?
                    .extract::<u32>()?,
            ];
            let resolution_percentage = render
                .getattr(intern!(py, "resolution_percentage"))?
                .extract::<u32>()?;
            let width = resolution[0]
                .checked_mul(resolution_percentage)
                .map(|value| value / 100)
                .ok_or_else(|| {
                    BlError::ValueError("camera render width overflows u32".to_owned())
                })?;
            let height = resolution[1]
                .checked_mul(resolution_percentage)
                .map(|value| value / 100)
                .ok_or_else(|| {
                    BlError::ValueError("camera render height overflows u32".to_owned())
                })?;
            if width == 0 || height == 0 {
                return Err(BlError::ValueError(
                    "camera render dimensions must be nonzero after percentage scaling".to_owned(),
                ));
            }
            if render
                .getattr(intern!(py, "use_border"))?
                .extract::<bool>()?
            {
                return Err(BlError::ValueError(
                    "camera calibration does not support render borders".to_owned(),
                ));
            }
            let pixel_aspect = [
                render
                    .getattr(intern!(py, "pixel_aspect_x"))?
                    .extract::<f64>()?,
                render
                    .getattr(intern!(py, "pixel_aspect_y"))?
                    .extract::<f64>()?,
            ];
            validate_positive_finite(pixel_aspect[0], "pixel_aspect_x")?;
            validate_positive_finite(pixel_aspect[1], "pixel_aspect_y")?;
            let frame = scene_value
                .getattr(intern!(py, "frame_current"))?
                .extract::<i32>()?;
            let subframe = scene_value
                .getattr(intern!(py, "frame_subframe"))?
                .extract::<f64>()?;
            ensure_finite(subframe, "scene subframe")?;
            (
                width,
                height,
                resolution,
                resolution_percentage,
                pixel_aspect,
                frame,
                subframe,
            )
        };

        let update = {
            let context = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "context"))?;
            let view_layer = context.getattr(intern!(py, "view_layer"))?;
            mesh_geometry::fenced(|| view_layer.call_method0(intern!(py, "update")))
        };
        let integrity = access.ensure_document_epoch(epoch);
        python_helpers::finish_with_cleanup(update, integrity)?;

        let scene_value = scene.bind(py);
        let object_value = object.bind(py);
        // Re-evaluation can run depsgraph handlers; the raw-tier helper fences it.
        let depsgraph = bpy::evaluated_depsgraph_get(py)?;
        let evaluated =
            object_value.call_method1(intern!(py, "evaluated_get"), (depsgraph.bind(py),))?;
        let camera_data = evaluated.getattr(intern!(py, "data"))?;
        let camera_type: String = camera_data.getattr(intern!(py, "type"))?.extract()?;
        let camera_name: String = camera_data.getattr(intern!(py, "name"))?.extract()?;
        let clip_start: f64 = camera_data.getattr(intern!(py, "clip_start"))?.extract()?;
        let clip_end: f64 = camera_data.getattr(intern!(py, "clip_end"))?.extract()?;
        validate_positive_finite(clip_start, "camera clip_start")?;
        validate_positive_finite(clip_end, "camera clip_end")?;
        if clip_start >= clip_end {
            return Err(BlError::ValueError(
                "camera clip_start must be less than clip_end".to_owned(),
            ));
        }
        let sensor_fit = camera_data.getattr(intern!(py, "sensor_fit"))?.extract()?;
        let lens: f64 = camera_data.getattr(intern!(py, "lens"))?.extract()?;
        let lens_shift = [
            camera_data
                .getattr(intern!(py, "shift_x"))?
                .extract::<f64>()?,
            camera_data
                .getattr(intern!(py, "shift_y"))?
                .extract::<f64>()?,
        ];
        ensure_finite(lens, "camera lens")?;
        ensure_finite(lens_shift[0], "camera shift_x")?;
        ensure_finite(lens_shift[1], "camera shift_y")?;

        let view_frame_kwargs = PyDict::new(py);
        view_frame_kwargs.set_item(intern!(py, "scene"), scene_value)?;
        let view_frame =
            camera_data.call_method(intern!(py, "view_frame"), (), Some(&view_frame_kwargs))?;
        let corners = read_frame_corners(&view_frame)?;
        let projection = match camera_type.as_str() {
            "PERSP" => perspective_projection(&corners, width, height)?,
            "ORTHO" => orthographic_projection(&corners, width, height)?,
            _ => {
                return Err(BlError::ValueError(format!(
                    "unsupported camera projection type {camera_type:?}"
                )));
            }
        };
        let matrix = read_matrix4(&evaluated.getattr(intern!(py, "matrix_world"))?)?;
        let world_to_camera = inverse_camera_transform(matrix)?;

        Ok(Self {
            width,
            height,
            frame,
            subframe,
            clip_start,
            clip_end,
            world_to_camera,
            projection,
            camera_name,
            resolution,
            resolution_percentage,
            pixel_aspect,
            sensor_fit,
            lens,
            lens_shift,
        })
    }

    /// Projects a finite world point and reports signed camera-axis depth and clip membership.
    ///
    /// Perspective projection rejects points at or behind the camera. Orthographic projection
    /// can return points behind the camera with negative depth and `inside_clip == false`.
    /// Because callers can construct or mutate this public calibration directly, this method
    /// validates the consumed dimensions, clip interval, projection scales, principal point, and
    /// finite affine camera transform with a unit orthogonal basis before projecting.
    /// The transform may include translation or reflection. Other calibration metadata is not
    /// used by this method.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the dimensions are zero, the clip interval is not
    /// positive, finite and increasing, a projection scale is not positive and finite, the
    /// principal point is not finite, `world_to_camera` is not a finite affine transform with a
    /// unit orthogonal basis, `world` is not finite, a perspective point is not in front of the
    /// camera, or the projected depth or pixel is not finite. No Python is called.
    pub fn project_world_point(&self, world: [f64; 3]) -> Result<CameraProjectedPoint> {
        if self.width == 0 || self.height == 0 {
            return Err(BlError::ValueError(
                "camera render dimensions must be nonzero".to_owned(),
            ));
        }
        validate_positive_finite(self.clip_start, "camera clip_start")?;
        validate_positive_finite(self.clip_end, "camera clip_end")?;
        if self.clip_start >= self.clip_end {
            return Err(BlError::ValueError(
                "camera clip_start must be less than clip_end".to_owned(),
            ));
        }
        match self.projection {
            CameraProjection::Perspective { fx, fy, cx, cy } => {
                validate_positive_finite(fx, "camera perspective fx")?;
                validate_positive_finite(fy, "camera perspective fy")?;
                ensure_finite(cx, "camera perspective cx")?;
                ensure_finite(cy, "camera perspective cy")?;
            }
            CameraProjection::Orthographic {
                scale_x,
                scale_y,
                cx,
                cy,
            } => {
                validate_positive_finite(scale_x, "camera orthographic scale_x")?;
                validate_positive_finite(scale_y, "camera orthographic scale_y")?;
                ensure_finite(cx, "camera orthographic cx")?;
                ensure_finite(cy, "camera orthographic cy")?;
            }
        }
        validate_world_to_camera(self.world_to_camera)?;
        for value in world {
            ensure_finite(value, "world point")?;
        }
        let local: [f64; 3] = array::from_fn(|row| {
            self.world_to_camera[row][0] * world[0]
                + self.world_to_camera[row][1] * world[1]
                + self.world_to_camera[row][2] * world[2]
                + self.world_to_camera[row][3]
        });
        let depth = -local[2];
        let pixel = match self.projection {
            CameraProjection::Perspective { fx, fy, cx, cy } => {
                if !depth.is_finite() || depth <= 0.0 {
                    return Err(BlError::ValueError(
                        "perspective point must be in front of the camera".to_owned(),
                    ));
                }
                [fx * local[0] / depth + cx, cy - fy * local[1] / depth]
            }
            CameraProjection::Orthographic {
                scale_x,
                scale_y,
                cx,
                cy,
            } => [scale_x * local[0] + cx, cy - scale_y * local[1]],
        };
        ensure_finite(depth, "projected depth")?;
        ensure_finite(pixel[0], "projected pixel x")?;
        ensure_finite(pixel[1], "projected pixel y")?;
        Ok(CameraProjectedPoint {
            pixel,
            depth,
            inside_image: pixel[0] >= -0.5
                && pixel[0] <= f64::from(self.width) - 0.5
                && pixel[1] >= -0.5
                && pixel[1] <= f64::from(self.height) - 0.5,
            inside_clip: depth >= self.clip_start && depth <= self.clip_end,
        })
    }
}

fn ensure_finite(value: f64, label: &str) -> Result<()> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(BlError::ValueError(format!("{label} must be finite")))
    }
}

fn validate_positive_finite(value: f64, label: &str) -> Result<()> {
    ensure_finite(value, label)?;
    if value > 0.0 {
        Ok(())
    } else {
        Err(BlError::ValueError(format!("{label} must be positive")))
    }
}

const CAMERA_AFFINE_TOLERANCE: f64 = 1e-9;
const CAMERA_BASIS_TOLERANCE: f64 = 1e-6;
const CAMERA_UNIT_LENGTH_TOLERANCE: f64 = 1e-12;

fn validate_affine_camera_matrix(matrix: [[f64; 4]; 4], label: &str) -> Result<()> {
    for value in matrix.into_iter().flatten() {
        ensure_finite(value, label)?;
    }
    if matrix[3][0].abs() > CAMERA_AFFINE_TOLERANCE
        || matrix[3][1].abs() > CAMERA_AFFINE_TOLERANCE
        || matrix[3][2].abs() > CAMERA_AFFINE_TOLERANCE
        || (matrix[3][3] - 1.0).abs() > CAMERA_AFFINE_TOLERANCE
    {
        return Err(BlError::ValueError(format!("{label} must be affine")));
    }
    Ok(())
}

fn validate_orthogonal_camera_basis(basis: [[f64; 3]; 3], label: &str) -> Result<()> {
    for left in 0..3 {
        for right in (left + 1)..3 {
            let dot = (0..3)
                .map(|row| basis[row][left] * basis[row][right])
                .sum::<f64>();
            if dot.abs() > CAMERA_BASIS_TOLERANCE {
                return Err(BlError::ValueError(format!("{label} has a sheared basis")));
            }
        }
    }
    Ok(())
}

fn validate_world_to_camera(matrix: [[f64; 4]; 4]) -> Result<()> {
    validate_affine_camera_matrix(matrix, "camera world_to_camera")?;
    let stored_basis_rows: [[f64; 3]; 3] =
        array::from_fn(|row| array::from_fn(|column| matrix[row][column]));
    // inverse_camera_transform stores the normalized source columns as rows of this matrix.
    // Validate that same orientation so its accepted shear tolerance carries through inversion.
    let source_basis_columns: [[f64; 3]; 3] =
        array::from_fn(|row| array::from_fn(|column| stored_basis_rows[column][row]));
    for row in &stored_basis_rows {
        let norm = row[0].hypot(row[1]).hypot(row[2]);
        if (norm - 1.0).abs() > CAMERA_UNIT_LENGTH_TOLERANCE {
            return Err(BlError::ValueError(
                "camera world_to_camera must have a unit basis".to_owned(),
            ));
        }
    }
    validate_orthogonal_camera_basis(source_basis_columns, "camera world_to_camera")
}

fn read_matrix4(value: &Bound<'_, PyAny>) -> Result<[[f64; 4]; 4]> {
    let mut matrix = [[0.0; 4]; 4];
    let mut row_count = 0;
    for row in value.try_iter()? {
        if row_count == 4 {
            return Err(BlError::ValueError("camera matrix must be 4x4".to_owned()));
        }
        let row = row?;
        let mut column_count = 0;
        for item in row.try_iter()? {
            if column_count == 4 {
                return Err(BlError::ValueError("camera matrix must be 4x4".to_owned()));
            }
            matrix[row_count][column_count] = item?.extract::<f64>()?;
            column_count += 1;
        }
        if column_count != 4 {
            return Err(BlError::ValueError("camera matrix must be 4x4".to_owned()));
        }
        row_count += 1;
    }
    if row_count != 4 {
        return Err(BlError::ValueError("camera matrix must be 4x4".to_owned()));
    }
    Ok(matrix)
}

fn inverse_camera_transform(matrix: [[f64; 4]; 4]) -> Result<[[f64; 4]; 4]> {
    validate_affine_camera_matrix(matrix, "camera world matrix")?;
    let mut rotation = [[0.0; 3]; 3];
    for column in 0..3 {
        let max_component = (0..3)
            .map(|row| matrix[row][column].abs())
            .fold(0.0, f64::max);
        if !max_component.is_finite() || max_component == 0.0 {
            return Err(BlError::ValueError(
                "camera world matrix has a singular basis".to_owned(),
            ));
        }
        let scaled: [f64; 3] = array::from_fn(|row| matrix[row][column] / max_component);
        let scaled_norm = scaled.iter().map(|value| value * value).sum::<f64>().sqrt();
        if !scaled_norm.is_finite() || scaled_norm == 0.0 {
            return Err(BlError::ValueError(
                "camera world matrix has a singular basis".to_owned(),
            ));
        }
        for row in 0..3 {
            rotation[row][column] = scaled[row] / scaled_norm;
        }
    }
    validate_orthogonal_camera_basis(rotation, "camera world matrix")?;
    let translation = [matrix[0][3], matrix[1][3], matrix[2][3]];
    let mut inverse = [[0.0; 4]; 4];
    for row in 0..3 {
        for column in 0..3 {
            inverse[row][column] = rotation[column][row];
        }
        inverse[row][3] = -(0..3)
            .map(|column| inverse[row][column] * translation[column])
            .sum::<f64>();
    }
    inverse[3][3] = 1.0;
    Ok(inverse)
}

fn read_frame_corners(value: &Bound<'_, PyAny>) -> Result<[[f64; 3]; 4]> {
    let mut corners = [[0.0; 3]; 4];
    let mut count = 0;
    for item in value.try_iter()? {
        if count == 4 {
            return Err(BlError::ValueError(
                "camera view frame must have four corners".to_owned(),
            ));
        }
        let vector = item?;
        for (axis, coordinate) in corners[count].iter_mut().enumerate() {
            *coordinate = vector.get_item(axis)?.extract::<f64>()?;
            ensure_finite(*coordinate, "camera view-frame corner")?;
        }
        count += 1;
    }
    if count != 4 {
        return Err(BlError::ValueError(
            "camera view frame must have four corners".to_owned(),
        ));
    }
    Ok(corners)
}

fn perspective_projection(
    corners: &[[f64; 3]; 4],
    width: u32,
    height: u32,
) -> Result<CameraProjection> {
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for corner in corners {
        let depth = -corner[2];
        validate_positive_finite(depth, "perspective view-frame depth")?;
        let x = corner[0] / depth;
        let y = corner[1] / depth;
        x_min = x_min.min(x);
        x_max = x_max.max(x);
        y_min = y_min.min(y);
        y_max = y_max.max(y);
    }
    let fx = f64::from(width) / (x_max - x_min);
    let fy = f64::from(height) / (y_max - y_min);
    let cx = -0.5 - fx * x_min;
    let cy = -0.5 + fy * y_max;
    for value in [fx, fy, cx, cy] {
        ensure_finite(value, "perspective calibration")?;
    }
    if fx <= 0.0 || fy <= 0.0 {
        return Err(BlError::ValueError(
            "camera view frame is degenerate".to_owned(),
        ));
    }
    Ok(CameraProjection::Perspective { fx, fy, cx, cy })
}

fn orthographic_projection(
    corners: &[[f64; 3]; 4],
    width: u32,
    height: u32,
) -> Result<CameraProjection> {
    let x_min = corners
        .iter()
        .map(|corner| corner[0])
        .fold(f64::INFINITY, f64::min);
    let x_max = corners
        .iter()
        .map(|corner| corner[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let y_min = corners
        .iter()
        .map(|corner| corner[1])
        .fold(f64::INFINITY, f64::min);
    let y_max = corners
        .iter()
        .map(|corner| corner[1])
        .fold(f64::NEG_INFINITY, f64::max);
    let scale_x = f64::from(width) / (x_max - x_min);
    let scale_y = f64::from(height) / (y_max - y_min);
    let cx = -0.5 - scale_x * x_min;
    let cy = -0.5 + scale_y * y_max;
    for value in [scale_x, scale_y, cx, cy] {
        ensure_finite(value, "orthographic calibration")?;
    }
    if scale_x <= 0.0 || scale_y <= 0.0 {
        return Err(BlError::ValueError(
            "camera view frame is degenerate".to_owned(),
        ));
    }
    Ok(CameraProjection::Orthographic {
        scale_x,
        scale_y,
        cx,
        cy,
    })
}

#[cfg(test)]
mod calibration_tests {
    use super::*;
    use std::f64::consts::FRAC_1_SQRT_2;

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "unit-normalized columns and the negated translation are exact in binary floats"
    )]
    fn transform_scale_normalization_avoids_overflow_and_underflow() {
        let matrix = [
            [1e300, 0.0, 0.0, 7.0],
            [0.0, 1e-300, 0.0, -3.0],
            [0.0, 0.0, 2.0, 5.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let inverse = inverse_camera_transform(matrix)
            .expect("extreme finite camera scales should normalize");
        assert_eq!(inverse[0][0], 1.0);
        assert_eq!(inverse[1][1], 1.0);
        assert_eq!(inverse[2][2], 1.0);
        assert_eq!(inverse[0][3], -7.0);
        assert_eq!(inverse[1][3], 3.0);
        assert_eq!(inverse[2][3], -5.0);
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "an axis-aligned column normalizes to exactly -1.0, so equality is the contract"
    )]
    fn transform_scale_normalization_preserves_reflections_and_rejects_shear() {
        let reflection = [
            [-2.0, 0.0, 0.0, 0.0],
            [0.0, 3.0, 0.0, 0.0],
            [0.0, 0.0, 4.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        assert_eq!(
            inverse_camera_transform(reflection)
                .expect("valid reflected camera transform should invert")[0][0],
            -1.0
        );

        let mut shear = reflection;
        shear[0][1] = 4e-6;
        assert!(
            inverse_camera_transform(shear).is_err(),
            "sheared camera transform must be rejected"
        );
    }

    #[test]
    fn inverse_of_rotated_near_limit_basis_preserves_constructor_tolerance() {
        let source_for_epsilon = |epsilon: f64| {
            let diagonal = (1.0 - epsilon).sqrt();
            let off_diagonal = ((1.0 + 2.0 * epsilon).sqrt() - diagonal) / 3.0;
            let square_root = [
                [diagonal + off_diagonal, off_diagonal, off_diagonal],
                [off_diagonal, diagonal + off_diagonal, off_diagonal],
                [off_diagonal, off_diagonal, diagonal + off_diagonal],
            ];
            let half_turn = FRAC_1_SQRT_2;
            let rotation = [
                [half_turn, -half_turn, 0.0],
                [half_turn, half_turn, 0.0],
                [0.0, 0.0, 1.0],
            ];
            let mut source = [
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            for row in 0..3 {
                for column in 0..3 {
                    source[row][column] = (0..3)
                        .map(|inner| rotation[row][inner] * square_root[inner][column])
                        .sum();
                }
            }
            source
        };

        let source = source_for_epsilon(0.9e-6);
        let world_to_camera =
            inverse_camera_transform(source).expect("basis within camera tolerance should invert");
        assert!(
            validate_world_to_camera(world_to_camera).is_ok(),
            "camera basis within tolerance must remain valid after inversion"
        );
        assert!(
            inverse_camera_transform(source_for_epsilon(1.0001e-6)).is_err(),
            "camera basis beyond tolerance must be rejected"
        );
    }
}
