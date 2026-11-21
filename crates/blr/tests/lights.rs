//! Live tests for the light-datablock subtype downcasts (`LightExt::as_*_light`).
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only lights` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::{BlResult, BlendProject, BlenderSession, Light_type, Object, ObjectExt};
    use pyo3::prelude::Python;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn light_subtype_downcasts() -> BlResult<()> {
        use blr::LightExt;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let z = [0.0, 0.0, 0.0];

            // Each light type's data must downcast to its concrete light subtype (the downcast
            // succeeding via `?` is the assertion).
            let sun = Object::try_new_light(access, Light_type::Sun, z, z)?;
            let _ = sun.light_data(access)?.as_sun_light(access)?;

            let point = Object::try_new_light(access, Light_type::Point, z, z)?;
            let _ = point.light_data(access)?.as_point_light(access)?;

            let spot = Object::try_new_light(access, Light_type::Spot, z, z)?;
            let _ = spot.light_data(access)?.as_spot_light(access)?;

            let area = Object::try_new_light(access, Light_type::Area, z, z)?;
            let _ = area.light_data(access)?.as_area_light(access)?;

            // Wrong-downcast contract: a sun light's data is not a spot light.
            assert!(
                sun.light_data(access)?.as_spot_light(access).is_err(),
                "downcasting a SUN light to SpotLight must fail"
            );
            Ok(())
        })
    }
}
