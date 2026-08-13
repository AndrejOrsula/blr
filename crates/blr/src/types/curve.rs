//! Ergonomics for the generated [`Curve`] and [`TextCurve`] data-blocks.
//!
//! Thin extension traits for the multi-step operations (create a data-block, build splines, make a
//! scene object); scalar properties come from the generated `CurveMethods`/`TextCurveMethods`
//! traits, so bring those into scope (e.g. via the prelude) to set `bevel_depth`, `body`, etc.
use crate::{error::BlError, result::Result, runtime::SessionAccess};
use blr_sys::bpy::types::Object;
use blr_sys::PyObjectBase;
use pyo3::{intern, prelude::*};

// Re-exported so callers can name the types via `blr::Curve` etc.; the `pub use` also brings them
// into scope for the `impl` targets below.
pub use blr_sys::bpy::types::{Curve, Curve_dimensions, TextCurve, TextCurve_align_x};

/// A single bezier control point: its position and both handle positions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BezierPoint {
    /// The control point position in 3D space.
    pub co: [f64; 3],
    /// The left (incoming) Bezier handle position in 3D space.
    pub handle_left: [f64; 3],
    /// The right (outgoing) Bezier handle position in 3D space.
    pub handle_right: [f64; 3],
}

/// Creates a new object wrapping `data` (any data-block) and links it into the active scene's
/// collection (`bpy.data.objects.new(name, data)` + `scene.collection.objects.link(obj)`).
fn object_from_data<'py>(
    access: SessionAccess<'_, 'py>,
    data: &Bound<'py, PyAny>,
    name: &str,
) -> Result<Object> {
    let py = access.raw_python();
    let bpy = py.import(intern!(py, "bpy"))?;
    let object: Object = bpy
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "objects"))?
        .call_method1(intern!(py, "new"), (name, data))?
        .extract()?;
    bpy.getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?
        .getattr(intern!(py, "collection"))?
        .getattr(intern!(py, "objects"))?
        .call_method1(intern!(py, "link"), (object.bind(py),))?;
    Ok(object)
}

/// Ergonomic extension methods for the generated [`Curve`] newtype.
///
/// Display properties (`dimensions`, `resolution_u`, `bevel_depth`, `extrude`, `fill_mode`) come
/// from the generated `CurveMethods` trait, not from here.
pub trait CurveExt: Sized {
    /// Creates a new, empty curve data-block (`bpy.data.curves.new(name, 'CURVE')`).
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;
    /// Adds a POLY spline through `points` (each a 3D coordinate; stored as 4D with weight 1.0).
    fn add_poly_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()>;
    /// Adds a BEZIER spline through `points` with automatically-computed smooth handles (`AUTO`).
    fn add_bezier_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()>;
    /// Adds a BEZIER spline with explicit `FREE` handles for every control point.
    fn add_bezier_spline_with_handles(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[BezierPoint],
        cyclic: bool,
    ) -> Result<()>;
    /// Adds a NURBS spline through `points` (each 3D; stored as 4D `co` with weight 1.0).
    ///
    /// `order` is the NURBS order (`order_u`, i.e. degree + 1); Blender clamps it to
    /// `[2, points.len()]`. `endpoint` sets `use_endpoint_u` (clamp the curve to its first and last
    /// control points).
    fn add_nurbs_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        order: i32,
        cyclic: bool,
        endpoint: bool,
    ) -> Result<()>;
    /// Adds a rational NURBS spline; each point is `[x, y, z, w]` where `w` is the control point's
    /// rational weight (stored as `co[3]`). See [`CurveExt::add_nurbs_spline`] for `order` and
    /// `endpoint`.
    fn add_nurbs_spline_with_weights(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 4]],
        order: i32,
        cyclic: bool,
        endpoint: bool,
    ) -> Result<()>;
    /// Creates a scene object wrapping this curve and links it into the active scene (`obj.type == 'CURVE'`).
    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object>;
}

impl CurveExt for Curve {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Curve> {
        let py = access.raw_python();
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "curves"))?
            .call_method1(intern!(py, "new"), (name, "CURVE"))?
            .extract()?)
    }

    fn add_poly_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        if points.is_empty() {
            return Err(BlError::ValueError(
                "cannot add a spline with no points".to_string(),
            ));
        }
        let spline = self
            .bind(py)
            .getattr(intern!(py, "splines"))?
            .call_method1(intern!(py, "new"), ("POLY",))?;
        let pts = spline.getattr(intern!(py, "points"))?;
        pts.call_method1(intern!(py, "add"), (points.len() - 1,))?;
        for (i, p) in points.iter().enumerate() {
            pts.get_item(i)?
                .setattr(intern!(py, "co"), [p[0], p[1], p[2], 1.0])?;
        }
        spline.setattr(intern!(py, "use_cyclic_u"), cyclic)?;
        Ok(())
    }

    fn add_bezier_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        if points.is_empty() {
            return Err(BlError::ValueError(
                "cannot add a spline with no points".to_string(),
            ));
        }
        let spline = self
            .bind(py)
            .getattr(intern!(py, "splines"))?
            .call_method1(intern!(py, "new"), ("BEZIER",))?;
        let pts = spline.getattr(intern!(py, "bezier_points"))?;
        pts.call_method1(intern!(py, "add"), (points.len() - 1,))?;
        for (i, co) in points.iter().enumerate() {
            let p = pts.get_item(i)?;
            p.setattr(intern!(py, "handle_left_type"), "AUTO")?;
            p.setattr(intern!(py, "handle_right_type"), "AUTO")?;
            p.setattr(intern!(py, "co"), *co)?;
        }
        spline.setattr(intern!(py, "use_cyclic_u"), cyclic)?;
        Ok(())
    }

    fn add_bezier_spline_with_handles(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[BezierPoint],
        cyclic: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        if points.is_empty() {
            return Err(BlError::ValueError(
                "cannot add a spline with no points".to_string(),
            ));
        }
        let spline = self
            .bind(py)
            .getattr(intern!(py, "splines"))?
            .call_method1(intern!(py, "new"), ("BEZIER",))?;
        let pts = spline.getattr(intern!(py, "bezier_points"))?;
        pts.call_method1(intern!(py, "add"), (points.len() - 1,))?;
        for (i, bp) in points.iter().enumerate() {
            let p = pts.get_item(i)?;
            p.setattr(intern!(py, "handle_left_type"), "FREE")?;
            p.setattr(intern!(py, "handle_right_type"), "FREE")?;
            p.setattr(intern!(py, "co"), bp.co)?;
            p.setattr(intern!(py, "handle_left"), bp.handle_left)?;
            p.setattr(intern!(py, "handle_right"), bp.handle_right)?;
        }
        spline.setattr(intern!(py, "use_cyclic_u"), cyclic)?;
        Ok(())
    }

    fn add_nurbs_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        order: i32,
        cyclic: bool,
        endpoint: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        if points.is_empty() {
            return Err(BlError::ValueError(
                "cannot add a spline with no points".to_string(),
            ));
        }
        let spline = self
            .bind(py)
            .getattr(intern!(py, "splines"))?
            .call_method1(intern!(py, "new"), ("NURBS",))?;
        let pts = spline.getattr(intern!(py, "points"))?;
        pts.call_method1(intern!(py, "add"), (points.len() - 1,))?;
        for (i, p) in points.iter().enumerate() {
            pts.get_item(i)?
                .setattr(intern!(py, "co"), [p[0], p[1], p[2], 1.0])?;
        }
        // Set order_u after the points exist so Blender clamps it against the real count.
        spline.setattr(intern!(py, "order_u"), order)?;
        spline.setattr(intern!(py, "use_endpoint_u"), endpoint)?;
        spline.setattr(intern!(py, "use_cyclic_u"), cyclic)?;
        Ok(())
    }

    fn add_nurbs_spline_with_weights(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 4]],
        order: i32,
        cyclic: bool,
        endpoint: bool,
    ) -> Result<()> {
        let py = access.raw_python();
        if points.is_empty() {
            return Err(BlError::ValueError(
                "cannot add a spline with no points".to_string(),
            ));
        }
        let spline = self
            .bind(py)
            .getattr(intern!(py, "splines"))?
            .call_method1(intern!(py, "new"), ("NURBS",))?;
        let pts = spline.getattr(intern!(py, "points"))?;
        pts.call_method1(intern!(py, "add"), (points.len() - 1,))?;
        for (i, p) in points.iter().enumerate() {
            pts.get_item(i)?.setattr(intern!(py, "co"), *p)?;
        }
        spline.setattr(intern!(py, "order_u"), order)?;
        spline.setattr(intern!(py, "use_endpoint_u"), endpoint)?;
        spline.setattr(intern!(py, "use_cyclic_u"), cyclic)?;
        Ok(())
    }

    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
        let py = access.raw_python();
        object_from_data(access, self.bind(py), name)
    }
}

/// Ergonomic extension methods for the generated [`TextCurve`] newtype.
///
/// Text properties (`body`, `size`, `extrude`, `bevel_depth`, `align_x`, …) come from the generated
/// `TextCurveMethods`/`CurveMethods` traits, not from here.
pub trait TextCurveExt: Sized {
    /// Creates a new text-curve data-block (`bpy.data.curves.new(name, 'FONT')`).
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;
    /// Creates a scene object wrapping this text curve and links it (`obj.type == 'FONT'`).
    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object>;
}

impl TextCurveExt for TextCurve {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<TextCurve> {
        let py = access.raw_python();
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "curves"))?
            .call_method1(intern!(py, "new"), (name, "FONT"))?
            .extract()?)
    }

    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
        let py = access.raw_python();
        object_from_data(access, self.bind(py), name)
    }
}
