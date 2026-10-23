//! Ergonomics for the generated [`Curve`] and [`TextCurve`] data-blocks.
//!
//! Thin extension traits for the multi-step operations (create a data-block, build splines, make a
//! scene object); scalar properties come from the generated `CurveMethods`/`TextCurveMethods`
//! traits, so bring those into scope (e.g. via the prelude) to set `bevel_depth`, `body`, etc.
use crate::{
    error::BlError, result::Result, runtime::SessionAccess,
    types::objects::creation::register_datablock_rollback, utils::transaction,
};
use blr_sys::PyObjectBase;
use blr_sys::bpy::types::{Object, ViewLayerMethods};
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

/// The explicit settings used when adding a NURBS spline.
///
/// Blender clamps `order` to the valid range for the supplied control points. `endpoint` enables
/// `use_endpoint_u`, and `cyclic` enables `use_cyclic_u`.
///
/// Replace a positional call such as `add_nurbs_spline(access, points, 3, false, true)` with
/// `add_nurbs_spline(access, points, NurbsOptions { order: 3, cyclic: false, endpoint: true })`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NurbsOptions {
    /// The NURBS order (`order_u`, degree + 1).
    pub order: i32,
    /// Whether the spline is cyclic.
    pub cyclic: bool,
    /// Whether the curve is clamped to its first and last control points.
    pub endpoint: bool,
}

/// Creates a new object wrapping `data` (any data-block) and links it into the active scene's
/// collection (`bpy.data.objects.new(name, data)` + `scene.collection.objects.link(obj)`).
fn object_from_data<'py>(
    access: SessionAccess<'_, 'py>,
    data: &Bound<'py, PyAny>,
    name: &str,
) -> Result<Object> {
    let py = access.checked_python()?;
    let bpy = py.import(intern!(py, "bpy"))?;
    let objects = bpy
        .getattr(intern!(py, "data"))?
        .getattr(intern!(py, "objects"))?;
    let scene_objects = bpy
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?
        .getattr(intern!(py, "collection"))?
        .getattr(intern!(py, "objects"))?;
    let view_layer = crate::bpy::context::view_layer(py)?.ok_or_else(|| {
        BlError::ValueError(
            "Blender context has no view layer to synchronize a new curve object".to_owned(),
        )
    })?;
    transaction::run("create linked curve object", |runner| {
        let raw_object = runner.non_restorable_step(|| {
            let result = crate::types::objects::mesh_geometry::fenced(|| {
                objects.call_method1(intern!(py, "new"), (name, data))
            });
            let result = result?;
            Ok(result)
        })?;
        // Register the exact raw ID before any fallible identity proof or generated-wrapper
        // extraction. Those failures must still attempt cleanup of this constructor's object.
        register_datablock_rollback(runner, py, &objects, &raw_object)?;
        let object: Object = runner.non_restorable_step(|| Ok(raw_object.extract()?))?;
        runner.non_restorable_step(|| {
            let result = crate::types::objects::mesh_geometry::fenced(|| {
                scene_objects.call_method1(intern!(py, "link"), (object.bind(py),))
            });
            result?;
            Ok(())
        })?;
        runner.irreversible_step(|| {
            crate::types::objects::mesh_geometry::fenced(|| {
                view_layer.update(py).map_err(Into::into)
            })
        })?;
        Ok(object)
    })
}

#[derive(Clone, Debug, PartialEq)]
enum SplineStep {
    AddPoints(usize),
    PointString {
        index: usize,
        field: &'static str,
        value: &'static str,
    },
    PointVec3 {
        index: usize,
        field: &'static str,
        value: [f64; 3],
    },
    PointVec4 {
        index: usize,
        field: &'static str,
        value: [f64; 4],
    },
    SplineBool {
        field: &'static str,
        value: bool,
    },
    SplineI32 {
        field: &'static str,
        value: i32,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct SplinePlan {
    kind: &'static str,
    points_collection: &'static str,
    steps: Vec<SplineStep>,
}

fn validate_blender_floats(values: impl IntoIterator<Item = f64>) -> Result<()> {
    if values
        .into_iter()
        .all(crate::utils::numeric::is_finite_blender_float)
    {
        Ok(())
    } else {
        Err(BlError::ValueError(
            "spline coordinates and weights must be finite and representable as Blender floats"
                .to_owned(),
        ))
    }
}

fn poly_plan(points: &[[f64; 3]], cyclic: bool) -> Result<SplinePlan> {
    if points.is_empty() {
        return Err(BlError::ValueError(
            "cannot add a spline with no points".to_owned(),
        ));
    }
    validate_blender_floats(points.iter().flatten().copied())?;
    let mut steps = vec![SplineStep::AddPoints(points.len() - 1)];
    steps.extend(
        points
            .iter()
            .enumerate()
            .map(|(index, point)| SplineStep::PointVec4 {
                index,
                field: "co",
                value: [point[0], point[1], point[2], 1.0],
            }),
    );
    steps.push(SplineStep::SplineBool {
        field: "use_cyclic_u",
        value: cyclic,
    });
    Ok(SplinePlan {
        kind: "POLY",
        points_collection: "points",
        steps,
    })
}

fn bezier_plan(points: &[[f64; 3]], cyclic: bool) -> Result<SplinePlan> {
    if points.is_empty() {
        return Err(BlError::ValueError(
            "cannot add a spline with no points".to_owned(),
        ));
    }
    validate_blender_floats(points.iter().flatten().copied())?;
    let mut steps = vec![SplineStep::AddPoints(points.len() - 1)];
    for (index, point) in points.iter().enumerate() {
        steps.push(SplineStep::PointString {
            index,
            field: "handle_left_type",
            value: "AUTO",
        });
        steps.push(SplineStep::PointString {
            index,
            field: "handle_right_type",
            value: "AUTO",
        });
        steps.push(SplineStep::PointVec3 {
            index,
            field: "co",
            value: *point,
        });
    }
    steps.push(SplineStep::SplineBool {
        field: "use_cyclic_u",
        value: cyclic,
    });
    Ok(SplinePlan {
        kind: "BEZIER",
        points_collection: "bezier_points",
        steps,
    })
}

fn bezier_handles_plan(points: &[BezierPoint], cyclic: bool) -> Result<SplinePlan> {
    if points.is_empty() {
        return Err(BlError::ValueError(
            "cannot add a spline with no points".to_owned(),
        ));
    }
    validate_blender_floats(points.iter().flat_map(|point| {
        point
            .co
            .into_iter()
            .chain(point.handle_left)
            .chain(point.handle_right)
    }))?;
    let mut steps = vec![SplineStep::AddPoints(points.len() - 1)];
    for (index, point) in points.iter().enumerate() {
        for (field, value) in [("handle_left_type", "FREE"), ("handle_right_type", "FREE")] {
            steps.push(SplineStep::PointString {
                index,
                field,
                value,
            });
        }
        for (field, value) in [
            ("co", point.co),
            ("handle_left", point.handle_left),
            ("handle_right", point.handle_right),
        ] {
            steps.push(SplineStep::PointVec3 {
                index,
                field,
                value,
            });
        }
    }
    steps.push(SplineStep::SplineBool {
        field: "use_cyclic_u",
        value: cyclic,
    });
    Ok(SplinePlan {
        kind: "BEZIER",
        points_collection: "bezier_points",
        steps,
    })
}

fn nurbs_plan(
    points: impl IntoIterator<Item = [f64; 4]>,
    options: NurbsOptions,
) -> Result<SplinePlan> {
    let points = points.into_iter().collect::<Vec<_>>();
    let point_count = points.len();
    if point_count == 0 {
        return Err(BlError::ValueError(
            "cannot add a spline with no points".to_owned(),
        ));
    }
    validate_blender_floats(points.iter().flatten().copied())?;
    let mut steps = vec![SplineStep::AddPoints(point_count - 1)];
    steps.extend(
        points
            .into_iter()
            .enumerate()
            .map(|(index, value)| SplineStep::PointVec4 {
                index,
                field: "co",
                value,
            }),
    );
    steps.extend([
        SplineStep::SplineI32 {
            field: "order_u",
            value: options.order,
        },
        SplineStep::SplineBool {
            field: "use_endpoint_u",
            value: options.endpoint,
        },
        SplineStep::SplineBool {
            field: "use_cyclic_u",
            value: options.cyclic,
        },
    ]);
    Ok(SplinePlan {
        kind: "NURBS",
        points_collection: "points",
        steps,
    })
}

trait SplineMutationBackend {
    type Spline;

    fn create(&self, kind: &str) -> Result<Self::Spline>;
    fn clone_spline(&self, spline: &Self::Spline) -> Self::Spline;
    fn remove(&self, spline: &Self::Spline) -> Result<()>;
    fn apply(
        &self,
        spline: &Self::Spline,
        points_collection: &str,
        step: &SplineStep,
    ) -> Result<()>;
}

fn execute_spline_plan<'a, B>(backend: &'a B, plan: &SplinePlan) -> Result<()>
where
    B: SplineMutationBackend,
    B::Spline: 'a,
{
    transaction::run("add curve spline", |runner| {
        let spline = runner.non_restorable_step(|| backend.create(plan.kind))?;
        let rollback_spline = backend.clone_spline(&spline);
        runner.register_rollback(move || backend.remove(&rollback_spline));
        for step in &plan.steps {
            runner.non_restorable_step(|| backend.apply(&spline, plan.points_collection, step))?;
        }
        Ok(())
    })
}

struct BlenderSplineBackend<'curve, 'py> {
    py: Python<'py>,
    curve: &'curve Curve,
}

impl SplineMutationBackend for BlenderSplineBackend<'_, '_> {
    type Spline = Py<PyAny>;

    fn create(&self, kind: &str) -> Result<Self::Spline> {
        let result = crate::types::objects::mesh_geometry::fenced(|| {
            self.curve
                .bind(self.py)
                .getattr(intern!(self.py, "splines"))?
                .call_method1(intern!(self.py, "new"), (kind,))
        });
        let result = result?;
        Ok(result.unbind())
    }

    fn clone_spline(&self, spline: &Self::Spline) -> Self::Spline {
        spline.clone_ref(self.py)
    }

    fn remove(&self, spline: &Self::Spline) -> Result<()> {
        let result = crate::types::objects::mesh_geometry::fenced(|| {
            self.curve
                .bind(self.py)
                .getattr(intern!(self.py, "splines"))?
                .call_method1(intern!(self.py, "remove"), (spline.bind(self.py),))
        });
        result?;
        Ok(())
    }

    fn apply(
        &self,
        spline: &Self::Spline,
        points_collection: &str,
        step: &SplineStep,
    ) -> Result<()> {
        let spline = spline.bind(self.py);
        match step {
            SplineStep::AddPoints(count) => {
                let result = crate::types::objects::mesh_geometry::fenced(|| {
                    spline
                        .getattr(points_collection)?
                        .call_method1(intern!(self.py, "add"), (*count,))
                });
                result?;
            }
            SplineStep::PointString {
                index,
                field,
                value,
            } => {
                let result = crate::types::objects::mesh_geometry::fenced(|| {
                    spline
                        .getattr(points_collection)?
                        .get_item(*index)?
                        .setattr(*field, *value)
                });
                result?;
            }
            SplineStep::PointVec3 {
                index,
                field,
                value,
            } => {
                let result = crate::types::objects::mesh_geometry::fenced(|| {
                    spline
                        .getattr(points_collection)?
                        .get_item(*index)?
                        .setattr(*field, *value)
                });
                result?;
            }
            SplineStep::PointVec4 {
                index,
                field,
                value,
            } => {
                let result = crate::types::objects::mesh_geometry::fenced(|| {
                    spline
                        .getattr(points_collection)?
                        .get_item(*index)?
                        .setattr(*field, *value)
                });
                result?;
            }
            SplineStep::SplineBool { field, value } => {
                let result =
                    crate::types::objects::mesh_geometry::fenced(|| spline.setattr(*field, *value));
                result?;
            }
            SplineStep::SplineI32 { field, value } => {
                let result =
                    crate::types::objects::mesh_geometry::fenced(|| spline.setattr(*field, *value));
                result?;
            }
        }
        Ok(())
    }
}

fn add_spline(curve: &Curve, access: SessionAccess<'_, '_>, plan: &SplinePlan) -> Result<()> {
    execute_spline_plan(
        &BlenderSplineBackend {
            py: access.checked_python()?,
            curve,
        },
        plan,
    )
}

/// Ergonomic extension methods for the generated [`Curve`] newtype.
///
/// Display properties (`dimensions`, `resolution_u`, `bevel_depth`, `extrude`, `fill_mode`) come
/// from the generated `CurveMethods` trait, not from here.
pub trait CurveExt: Sized {
    /// Creates a new, empty curve data-block (`bpy.data.curves.new(name, 'CURVE')`).
    ///
    /// # Errors
    ///
    /// Propagates the Python error if `bpy.data.curves` cannot be resolved. A failure of
    /// `bpy.data.curves.new(name, 'CURVE')` or of wrapping the created ID is reported as
    /// [`BlError::PartialMutation`] after removal of the new datablock is attempted; a removal
    /// failure is retained as cleanup context.
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;
    /// Adds a POLY spline through `points` (each a 3D coordinate; stored as 4D with weight 1.0).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender call if `points` is empty or any
    /// coordinate is not finite or not representable as a Blender float. A failure while creating
    /// the spline or writing its points and settings is reported as [`BlError::PartialMutation`]
    /// after removal of the new spline is attempted; a removal failure is retained as cleanup
    /// context.
    fn add_poly_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()>;
    /// Adds a BEZIER spline through `points` with automatically-computed smooth handles (`AUTO`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender call if `points` is empty or any
    /// coordinate is not finite or not representable as a Blender float. A failure while creating
    /// the spline or writing its points and settings is reported as [`BlError::PartialMutation`]
    /// after removal of the new spline is attempted; a removal failure is retained as cleanup
    /// context.
    fn add_bezier_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()>;
    /// Adds a BEZIER spline with explicit `FREE` handles for every control point.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender call if `points` is empty or any point or
    /// handle coordinate is not finite or not representable as a Blender float. A failure while
    /// creating the spline or writing its points and settings is reported as
    /// [`BlError::PartialMutation`] after removal of the new spline is attempted; a removal failure
    /// is retained as cleanup context.
    fn add_bezier_spline_with_handles(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[BezierPoint],
        cyclic: bool,
    ) -> Result<()>;
    /// Adds a NURBS spline through `points` (each 3D; stored as 4D `co` with weight 1.0).
    ///
    /// `options.order` is the NURBS order (`order_u`, i.e. degree + 1); Blender clamps it to
    /// `[2, points.len()]`. The remaining settings control cyclic and endpoint behavior.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender call if `points` is empty or any
    /// coordinate is not finite or not representable as a Blender float. `options.order` is passed
    /// through for Blender to clamp. A failure while creating the spline or writing its points and
    /// settings is reported as [`BlError::PartialMutation`] after removal of the new spline is
    /// attempted; a removal failure is retained as cleanup context.
    fn add_nurbs_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        options: NurbsOptions,
    ) -> Result<()>;
    /// Adds a rational NURBS spline; each point is `[x, y, z, w]` where `w` is the control point's
    /// rational weight (stored as `co[3]`). See [`CurveExt::add_nurbs_spline`] for the options.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any Blender call if `points` is empty or any
    /// coordinate or weight is not finite or not representable as a Blender float. `options.order`
    /// is passed through for Blender to clamp. A failure while creating the spline or writing its
    /// points and settings is reported as [`BlError::PartialMutation`] after removal of the new
    /// spline is attempted; a removal failure is retained as cleanup context.
    fn add_nurbs_spline_with_weights(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 4]],
        options: NurbsOptions,
    ) -> Result<()>;
    /// Creates a scene object wrapping this curve and links it into the active scene (`obj.type == 'CURVE'`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the Blender context has no view layer, and propagates
    /// Python errors from resolving `bpy.data.objects` or the active scene collection. A failure
    /// while creating, wrapping, or linking the object, or updating the view layer, is reported as
    /// [`BlError::PartialMutation`] after removal of any created object is attempted.
    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object>;
}

impl CurveExt for Curve {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Curve> {
        let py = access.checked_python()?;
        let curves = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "curves"))?;
        transaction::run("create curve datablock", |runner| {
            let raw_curve = runner.non_restorable_step(|| {
                let result = crate::types::objects::mesh_geometry::fenced(|| {
                    curves.call_method1(intern!(py, "new"), (name, "CURVE"))
                });
                let result = result?;
                Ok(result)
            })?;
            // Keep the exact raw returned ID as the rollback witness before identity proof or
            // generated-wrapper extraction can fail.
            register_datablock_rollback(runner, py, &curves, &raw_curve)?;
            runner.non_restorable_step(|| Ok(raw_curve.extract()?))
        })
    }

    fn add_poly_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()> {
        add_spline(self, access, &poly_plan(points, cyclic)?)
    }

    fn add_bezier_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        cyclic: bool,
    ) -> Result<()> {
        add_spline(self, access, &bezier_plan(points, cyclic)?)
    }

    fn add_bezier_spline_with_handles(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[BezierPoint],
        cyclic: bool,
    ) -> Result<()> {
        add_spline(self, access, &bezier_handles_plan(points, cyclic)?)
    }

    fn add_nurbs_spline(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 3]],
        options: NurbsOptions,
    ) -> Result<()> {
        add_spline(
            self,
            access,
            &nurbs_plan(
                points
                    .iter()
                    .map(|point| [point[0], point[1], point[2], 1.0]),
                options,
            )?,
        )
    }

    fn add_nurbs_spline_with_weights(
        &self,
        access: SessionAccess<'_, '_>,
        points: &[[f64; 4]],
        options: NurbsOptions,
    ) -> Result<()> {
        add_spline(self, access, &nurbs_plan(points.iter().copied(), options)?)
    }

    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
        let py = access.checked_python()?;
        object_from_data(access, self.bind(py), name)
    }
}

/// Ergonomic extension methods for the generated [`TextCurve`] newtype.
///
/// Text properties (`body`, `size`, `extrude`, `bevel_depth`, `align_x`, …) come from the generated
/// `TextCurveMethods`/`CurveMethods` traits, not from here.
pub trait TextCurveExt: Sized {
    /// Creates a new text-curve data-block (`bpy.data.curves.new(name, 'FONT')`).
    ///
    /// # Errors
    ///
    /// Propagates the Python error if `bpy.data.curves` cannot be resolved. A failure of
    /// `bpy.data.curves.new(name, 'FONT')` or of wrapping the created ID is reported as
    /// [`BlError::PartialMutation`] after removal of the new datablock is attempted; a removal
    /// failure is retained as cleanup context.
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;
    /// Creates a scene object wrapping this text curve and links it (`obj.type == 'FONT'`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the Blender context has no view layer, and propagates
    /// Python errors from resolving `bpy.data.objects` or the active scene collection. A failure
    /// while creating, wrapping, or linking the object, or updating the view layer, is reported as
    /// [`BlError::PartialMutation`] after removal of any created object is attempted.
    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object>;
}

impl TextCurveExt for TextCurve {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<TextCurve> {
        let py = access.checked_python()?;
        let curves = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "curves"))?;
        transaction::run("create text datablock", |runner| {
            let raw_curve = runner.non_restorable_step(|| {
                let result = crate::types::objects::mesh_geometry::fenced(|| {
                    curves.call_method1(intern!(py, "new"), (name, "FONT"))
                });
                let result = result?;
                Ok(result)
            })?;
            register_datablock_rollback(runner, py, &curves, &raw_curve)?;
            runner.non_restorable_step(|| Ok(raw_curve.extract()?))
        })
    }

    fn to_object(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<Object> {
        let py = access.checked_python()?;
        object_from_data(access, self.bind(py), name)
    }
}

#[cfg(test)]
mod transaction_tests {
    use std::{cell::RefCell, collections::BTreeMap};

    use super::*;

    #[derive(Default)]
    struct RecordingState {
        splines: BTreeMap<String, Vec<SplineStep>>,
        attempt: usize,
        fail_at: Option<usize>,
        fail_remove: bool,
        rollback_order: Vec<&'static str>,
    }

    #[derive(Default)]
    struct RecordingBackend {
        state: RefCell<RecordingState>,
    }

    impl SplineMutationBackend for RecordingBackend {
        type Spline = String;

        fn create(&self, kind: &str) -> Result<Self::Spline> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            if state.fail_at == Some(attempt) {
                return Err(BlError::ValueError(format!("step {attempt} failed")));
            }
            state.splines.insert(kind.to_owned(), Vec::new());
            Ok(kind.to_owned())
        }

        fn clone_spline(&self, spline: &Self::Spline) -> Self::Spline {
            spline.clone()
        }

        fn remove(&self, spline: &Self::Spline) -> Result<()> {
            let mut state = self.state.borrow_mut();
            state.rollback_order.push("spline");
            if state.fail_remove {
                return Err(BlError::ValueError("removing spline failed".to_owned()));
            }
            state.splines.remove(spline);
            Ok(())
        }

        fn apply(
            &self,
            spline: &Self::Spline,
            _points_collection: &str,
            step: &SplineStep,
        ) -> Result<()> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            state.splines.get_mut(spline).unwrap().push(step.clone());
            if state.fail_at == Some(attempt) {
                Err(BlError::ValueError(format!("step {attempt} failed")))
            } else {
                Ok(())
            }
        }
    }

    fn plans() -> Vec<SplinePlan> {
        vec![
            poly_plan(&[[1.0, 2.0, 3.0]], false).unwrap(),
            bezier_plan(&[[1.0, 2.0, 3.0]], true).unwrap(),
            bezier_handles_plan(
                &[BezierPoint {
                    co: [1.0, 2.0, 3.0],
                    handle_left: [0.0, 2.0, 3.0],
                    handle_right: [2.0, 2.0, 3.0],
                }],
                false,
            )
            .unwrap(),
            nurbs_plan(
                [[1.0, 2.0, 3.0, 1.0]],
                NurbsOptions {
                    order: 3,
                    cyclic: false,
                    endpoint: true,
                },
            )
            .unwrap(),
        ]
    }

    #[test]
    fn nurbs_options_forward_all_fields_to_the_spline_plan() {
        let plan = nurbs_plan(
            [[1.0, 2.0, 3.0, 1.0], [4.0, 5.0, 6.0, 0.5]],
            NurbsOptions {
                order: 5,
                cyclic: true,
                endpoint: false,
            },
        )
        .unwrap();
        let backend = RecordingBackend::default();
        execute_spline_plan(&backend, &plan).unwrap();
        let expected = [
            SplineStep::AddPoints(1),
            SplineStep::PointVec4 {
                index: 0,
                field: "co",
                value: [1.0, 2.0, 3.0, 1.0],
            },
            SplineStep::PointVec4 {
                index: 1,
                field: "co",
                value: [4.0, 5.0, 6.0, 0.5],
            },
            SplineStep::SplineI32 {
                field: "order_u",
                value: 5,
            },
            SplineStep::SplineBool {
                field: "use_endpoint_u",
                value: false,
            },
            SplineStep::SplineBool {
                field: "use_cyclic_u",
                value: true,
            },
        ];
        assert_eq!(
            backend
                .state
                .borrow()
                .splines
                .get("NURBS")
                .unwrap()
                .as_slice(),
            expected.as_slice()
        );
    }

    #[test]
    fn every_spline_plan_failure_removes_the_created_spline() {
        for plan in plans() {
            for fail_at in 0..=plan.steps.len() {
                let backend = RecordingBackend {
                    state: RefCell::new(RecordingState {
                        fail_at: Some(fail_at),
                        ..RecordingState::default()
                    }),
                };
                let result = execute_spline_plan(&backend, &plan);
                assert!(result.is_err(), "failure {fail_at} must fail");
                let state = backend.state.borrow();
                assert!(state.splines.is_empty(), "failure {fail_at} leaked spline");
                let expected: &[&str] = if fail_at == 0 { &[] } else { &["spline"] };
                assert_eq!(state.rollback_order, expected, "failure {fail_at}");
            }
        }
    }

    #[test]
    fn spline_plan_preserves_primary_and_remove_failure() {
        let plan = bezier_plan(&[[1.0, 2.0, 3.0]], false).unwrap();
        let backend = RecordingBackend {
            state: RefCell::new(RecordingState {
                fail_at: Some(plan.steps.len()),
                fail_remove: true,
                ..RecordingState::default()
            }),
        };
        let error = execute_spline_plan(&backend, &plan).expect_err("last step must fail");
        assert!(matches!(error, BlError::PrimaryAndCleanup { .. }));
        assert_eq!(backend.state.borrow().rollback_order, ["spline"]);
        assert!(error.to_string().contains("step"));
        assert!(error.to_string().contains("removing spline failed"));
    }

    #[test]
    fn spline_plans_prevalidate_empty_and_unrepresentable_points() {
        assert!(matches!(poly_plan(&[], false), Err(BlError::ValueError(_))));
        assert!(matches!(
            nurbs_plan(
                std::iter::empty(),
                NurbsOptions {
                    order: 2,
                    cyclic: false,
                    endpoint: false,
                }
            ),
            Err(BlError::ValueError(_))
        ));
        assert!(matches!(
            bezier_plan(&[[f64::NAN, 0.0, 0.0]], false),
            Err(BlError::ValueError(_))
        ));
        assert!(matches!(
            bezier_plan(&[[f64::from(f32::MAX) * 2.0, 0.0, 0.0]], false),
            Err(BlError::ValueError(_))
        ));
        assert!(matches!(
            nurbs_plan(
                [[0.0, 0.0, 0.0, f64::INFINITY]],
                NurbsOptions {
                    order: 2,
                    cyclic: false,
                    endpoint: false,
                }
            ),
            Err(BlError::ValueError(_))
        ));
    }
}
