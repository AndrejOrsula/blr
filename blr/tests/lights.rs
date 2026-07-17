//! Live tests for the light-datablock subtype downcasts (`LightExt::as_*_light`).
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `cargo test -p blr -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Light_type, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn light_subtype_downcasts() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let z = [0.0, 0.0, 0.0];

            // Each light type's data must downcast to its concrete light subtype (the downcast
            // succeeding via `?` is the assertion).
            let sun = Object::new_light(py, Light_type::Sun, z, z)?;
            let _ = sun.light_data(py)?.as_sun_light(py)?;

            let point = Object::new_light(py, Light_type::Point, z, z)?;
            let _ = point.light_data(py)?.as_point_light(py)?;

            let spot = Object::new_light(py, Light_type::Spot, z, z)?;
            let _ = spot.light_data(py)?.as_spot_light(py)?;

            let area = Object::new_light(py, Light_type::Area, z, z)?;
            let _ = area.light_data(py)?.as_area_light(py)?;

            // Wrong-downcast contract: a sun light's data is not a spot light.
            assert!(
                sun.light_data(py)?.as_spot_light(py).is_err(),
                "downcasting a SUN light to SpotLight must fail"
            );
            Ok(())
        })
    }
}
