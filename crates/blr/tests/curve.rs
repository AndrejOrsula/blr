//! Runtime integration for the curve/text ergonomics slice: build a curve with splines and a text
//! curve through the public API, turn each into a scene object, and assert the object types + a
//! generated-setter round-trip.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded `bpy`;
//! run `bash scripts/run_live_tests.sh --only curve` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::{
        BezierPoint, BlError, BlResult, BlendProject, BlenderSession, CurveExt, NurbsOptions,
        Object_mode, ObjectExt, PyObjectBase, SplineCycle,
    };
    use blr::{Curve, TextCurve};
    use pyo3::intern;
    use pyo3::prelude::Python;
    use pyo3::types::PyAnyMethods;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    #[allow(
        clippy::float_cmp,
        reason = "spline control points are small integers that Blender stores exactly"
    )]
    fn curve_and_text() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            use blr::prelude::{CurveMethods, TextCurveExt, TextCurveMethods};

            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let data = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?;
            let curves = data.getattr(intern!(py, "curves"))?;
            let objects = data.getattr(intern!(py, "objects"))?;
            let curve_count = curves.len()?;
            let object_count = objects.len()?;

            // Curve: poly + auto-bezier + explicit-bezier splines, plus a generated setter.
            let curve = Curve::try_new(access, "Path")?;
            assert_eq!(curves.len()?, curve_count + 1);
            curve.add_poly_spline(
                access,
                &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 1.0, 0.0]],
                SplineCycle::Open,
            )?;
            curve.add_bezier_spline(
                access,
                &[[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [3.0, 0.0, 0.0]],
                SplineCycle::Open,
            )?;
            curve.add_bezier_spline_with_handles(
                access,
                &[
                    BezierPoint {
                        co: [0.0, 0.0, 0.0],
                        handle_left: [-1.0, 0.0, 0.0],
                        handle_right: [1.0, 0.0, 0.0],
                    },
                    BezierPoint {
                        co: [2.0, 0.0, 0.0],
                        handle_left: [1.0, 0.0, 0.0],
                        handle_right: [3.0, 0.0, 0.0],
                    },
                ],
                SplineCycle::Open,
            )?;
            curve.add_nurbs_spline(
                access,
                &[
                    [0.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [2.0, 0.0, 0.0],
                    [3.0, 1.0, 0.0],
                ],
                NurbsOptions {
                    order: 3,
                    cyclic: false,
                    endpoint: true,
                },
            )?;
            curve.add_nurbs_spline_with_weights(
                access,
                &[
                    [0.0, 0.0, 0.0, 1.0],
                    [1.0, 2.0, 0.0, 5.0],
                    [2.0, 0.0, 0.0, 1.0],
                ],
                NurbsOptions {
                    order: 2,
                    cyclic: true,
                    endpoint: false,
                },
            )?;
            curve.set_bevel_depth(py, 0.1)?; // generated CurveMethods setter via prelude
            let bevel_depth: f64 = curve.bevel_depth(py)?;
            assert!(
                (bevel_depth - 0.1).abs() < 1e-6,
                "bevel_depth round-trip (got {bevel_depth})"
            );
            let curve_obj = curve.to_object(access, "Path")?;
            assert_eq!(objects.len()?, object_count + 1);
            let curve_type: String = curve_obj.bind(py).getattr(intern!(py, "type"))?.extract()?;
            assert_eq!(curve_type, "CURVE", "curve object type");
            // `to_object` must update the active view layer before returning, so context-scoped
            // operations can use the newly linked object immediately.
            curve_obj.set_active(access)?;
            curve_obj.set_mode(access, Object_mode::Edit)?;
            curve_obj.set_mode(access, Object_mode::Object)?;
            let n_splines = curve.bind(py).getattr(intern!(py, "splines"))?.len()?;
            assert_eq!(n_splines, 5, "expected 5 splines, got {n_splines}");

            // Both NURBS entry points must forward each named option to Blender.
            let splines = curve.bind(py).getattr(intern!(py, "splines"))?;
            let nurbs = splines.get_item(3)?;
            assert_eq!(nurbs.getattr(intern!(py, "order_u"))?.extract::<i32>()?, 3);
            assert!(
                !nurbs
                    .getattr(intern!(py, "use_cyclic_u"))?
                    .extract::<bool>()?,
                "unweighted nurbs spline is not cyclic"
            );
            assert!(
                nurbs
                    .getattr(intern!(py, "use_endpoint_u"))?
                    .extract::<bool>()?,
                "unweighted nurbs spline uses endpoint interpolation"
            );
            let unweighted_co: [f64; 4] = nurbs
                .getattr(intern!(py, "points"))?
                .get_item(0)?
                .getattr(intern!(py, "co"))?
                .extract()?;
            assert_eq!(unweighted_co, [0.0, 0.0, 0.0, 1.0]);
            let weighted_nurbs = splines.get_item(4)?;
            assert_eq!(
                weighted_nurbs
                    .getattr(intern!(py, "order_u"))?
                    .extract::<i32>()?,
                2
            );
            assert!(
                weighted_nurbs
                    .getattr(intern!(py, "use_cyclic_u"))?
                    .extract::<bool>()?,
                "weighted nurbs spline is cyclic"
            );
            assert!(
                !weighted_nurbs
                    .getattr(intern!(py, "use_endpoint_u"))?
                    .extract::<bool>()?,
                "weighted nurbs spline does not use endpoint interpolation"
            );
            let weighted_co: [f64; 4] = weighted_nurbs
                .getattr(intern!(py, "points"))?
                .get_item(1)?
                .getattr(intern!(py, "co"))?
                .extract()?;
            assert_eq!(weighted_co, [1.0, 2.0, 0.0, 5.0]);

            // Finite f64 values outside Blender's f32 range fail before spline allocation.
            let spline_count = splines.len()?;
            let too_large = f64::from(f32::MAX) * 2.0;
            assert!(
                matches!(
                    curve.add_poly_spline(access, &[[too_large, 0.0, 0.0]], SplineCycle::Open),
                    Err(BlError::ValueError(_))
                ),
                "poly spline rejects coordinates outside blender f32 range"
            );
            assert!(
                matches!(
                    curve.add_nurbs_spline(
                        access,
                        &[[too_large, 0.0, 0.0]],
                        NurbsOptions {
                            order: 2,
                            cyclic: false,
                            endpoint: false,
                        },
                    ),
                    Err(BlError::ValueError(_))
                ),
                "nurbs spline rejects coordinates outside blender f32 range"
            );
            assert!(
                matches!(
                    curve.add_bezier_spline_with_handles(
                        access,
                        &[BezierPoint {
                            co: [0.0; 3],
                            handle_left: [too_large, 0.0, 0.0],
                            handle_right: [0.0; 3],
                        }],
                        SplineCycle::Open,
                    ),
                    Err(BlError::ValueError(_))
                ),
                "bezier spline rejects handles outside blender f32 range"
            );
            assert!(
                matches!(
                    curve.add_nurbs_spline_with_weights(
                        access,
                        &[[0.0, 0.0, 0.0, too_large]],
                        NurbsOptions {
                            order: 2,
                            cyclic: false,
                            endpoint: false,
                        },
                    ),
                    Err(BlError::ValueError(_))
                ),
                "weighted nurbs spline rejects weights outside blender f32 range"
            );
            assert_eq!(
                splines.len()?,
                spline_count,
                "invalid values allocate no splines"
            );

            // Never-panic guarantee: an empty points slice must yield BlError::ValueError (the
            // guard protecting the len()-1 underflow), not a panic. Deterministic — the guard
            // fires before any Python call.
            assert!(
                matches!(
                    curve.add_poly_spline(access, &[], SplineCycle::Open),
                    Err(BlError::ValueError(_))
                ),
                "empty poly points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_bezier_spline(access, &[], SplineCycle::Open),
                    Err(BlError::ValueError(_))
                ),
                "empty bezier points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_bezier_spline_with_handles(access, &[], SplineCycle::Open),
                    Err(BlError::ValueError(_))
                ),
                "empty explicit-handle bezier points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_nurbs_spline(
                        access,
                        &[],
                        NurbsOptions {
                            order: 3,
                            cyclic: false,
                            endpoint: true,
                        }
                    ),
                    Err(BlError::ValueError(_))
                ),
                "empty nurbs points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_nurbs_spline_with_weights(
                        access,
                        &[],
                        NurbsOptions {
                            order: 3,
                            cyclic: false,
                            endpoint: true,
                        }
                    ),
                    Err(BlError::ValueError(_))
                ),
                "empty weighted-nurbs points must yield BlError::ValueError"
            );

            // Text: create, set body via generated setter, make object.
            let text = TextCurve::try_new(access, "Label")?;
            assert_eq!(curves.len()?, curve_count + 2);
            text.set_body(py, "Hello")?; // generated TextCurveMethods setter via prelude
            let body: String = text.body(py)?;
            assert_eq!(body, "Hello", "body round-trip");
            let text_obj = text.to_object(access, "Label")?;
            assert_eq!(objects.len()?, object_count + 2);
            let text_type: String = text_obj.bind(py).getattr(intern!(py, "type"))?.extract()?;
            assert_eq!(text_type, "FONT", "text object type");
            text_obj.set_active(access)?;
            text_obj.set_mode(access, Object_mode::Edit)?;
            text_obj.set_mode(access, Object_mode::Object)?;
            Ok(())
        })
    }
}
