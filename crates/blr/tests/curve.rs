//! Runtime integration for the curve/text ergonomics slice: build a curve with splines and a text
//! curve through the public API, turn each into a scene object, and assert the object types + a
//! generated-setter round-trip.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded `bpy`;
//! run it with `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Curve, Object_mode, TextCurve};
    use pyo3::{intern, prelude::*};

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn curve_and_text() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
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
            let curve = Curve::new(access, "Path")?;
            assert_eq!(curves.len()?, curve_count + 1);
            curve.add_poly_spline(
                access,
                &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 1.0, 0.0]],
                false,
            )?;
            curve.add_bezier_spline(
                access,
                &[[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [3.0, 0.0, 0.0]],
                false,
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
                false,
            )?;
            curve.add_nurbs_spline(
                access,
                &[
                    [0.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [2.0, 0.0, 0.0],
                    [3.0, 1.0, 0.0],
                ],
                3,
                false,
                true,
            )?;
            curve.add_nurbs_spline_with_weights(
                access,
                &[
                    [0.0, 0.0, 0.0, 1.0],
                    [1.0, 2.0, 0.0, 5.0],
                    [2.0, 0.0, 0.0, 1.0],
                ],
                3,
                false,
                true,
            )?;
            curve.set_bevel_depth(py, 0.1)?; // generated CurveMethods setter via prelude
            let bevel_depth: f64 = curve.bevel_depth(py)?;
            assert!(
                (bevel_depth - 0.1).abs() < 1e-6,
                "bevel_depth round-trip (got {bevel_depth})"
            );
            let curve_obj = curve.to_object(access, "Path")?;
            assert_eq!(objects.len()?, object_count + 1);
            let ctype: String = curve_obj.bind(py).getattr(intern!(py, "type"))?.extract()?;
            assert_eq!(ctype, "CURVE", "curve object type");
            // `to_object` must update the active view layer before returning, so context-scoped
            // operations can use the newly linked object immediately.
            curve_obj.set_active(access)?;
            curve_obj.set_mode(access, Object_mode::Edit)?;
            curve_obj.set_mode(access, Object_mode::Object)?;
            let n_splines = curve.bind(py).getattr(intern!(py, "splines"))?.len()?;
            assert_eq!(n_splines, 5, "expected 5 splines, got {n_splines}");

            // Never-panic guarantee: an empty points slice must yield BlError::ValueError (the
            // guard protecting the len()-1 underflow), not a panic. Deterministic — the guard
            // fires before any Python call.
            assert!(
                matches!(
                    curve.add_poly_spline(access, &[], false),
                    Err(BlError::ValueError(_))
                ),
                "empty poly points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_bezier_spline(access, &[], false),
                    Err(BlError::ValueError(_))
                ),
                "empty bezier points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_bezier_spline_with_handles(access, &[], false),
                    Err(BlError::ValueError(_))
                ),
                "empty explicit-handle bezier points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_nurbs_spline(access, &[], 3, false, true),
                    Err(BlError::ValueError(_))
                ),
                "empty nurbs points must yield BlError::ValueError"
            );
            assert!(
                matches!(
                    curve.add_nurbs_spline_with_weights(access, &[], 3, false, true),
                    Err(BlError::ValueError(_))
                ),
                "empty weighted-nurbs points must yield BlError::ValueError"
            );

            // Text: create, set body via generated setter, make object.
            let text = TextCurve::new(access, "Label")?;
            assert_eq!(curves.len()?, curve_count + 2);
            text.set_body(py, "Hello")?; // generated TextCurveMethods setter via prelude
            let body: String = text.body(py)?;
            assert_eq!(body, "Hello", "body round-trip");
            let text_obj = text.to_object(access, "Label")?;
            assert_eq!(objects.len()?, object_count + 2);
            let ttype: String = text_obj.bind(py).getattr(intern!(py, "type"))?.extract()?;
            assert_eq!(ttype, "FONT", "text object type");
            text_obj.set_active(access)?;
            text_obj.set_mode(access, Object_mode::Edit)?;
            text_obj.set_mode(access, Object_mode::Object)?;
            Ok(())
        })
    }
}
