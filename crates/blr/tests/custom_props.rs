//! Runtime integration for the custom-property (`IdExt`) slice: set/get/has/remove/keys
//! round-trips on an `Object`, plus a set/get on a second datablock (`Scene`) to prove
//! the blanket impl reaches more than one ID type.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live
//! embedded `bpy`; run it with `cargo test -p blr --features python -- --ignored`
//! inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::Object;
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn custom_properties_round_trip() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let obj = Object::new_mesh(access, [0.0; 3], [0.0; 3])?;

            // Scalar + string + array round-trips.
            obj.set_custom_property(access, "class_id", 3_i64)?;
            obj.set_custom_property(access, "mass", 1.5_f64)?;
            obj.set_custom_property(access, "label", "cube")?;
            obj.set_custom_property(
                access,
                "bbox",
                [0.0_f64, 0.0, 0.0, 1.0, 1.0, 1.0].as_slice(),
            )?;

            assert_eq!(obj.custom_property::<i64>(access, "class_id")?, Some(3));
            assert!((obj.custom_property::<f64>(access, "mass")?.unwrap() - 1.5).abs() < 1e-9);
            assert_eq!(
                obj.custom_property::<String>(access, "label")?.as_deref(),
                Some("cube")
            );
            assert_eq!(
                obj.custom_property::<Vec<f64>>(access, "bbox")?,
                Some(vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0])
            );

            // bool is stored as int (id-properties have no boolean type).
            obj.set_custom_property(access, "flag", true)?;
            assert_eq!(obj.custom_property::<i64>(access, "flag")?, Some(1));

            // Presence + key listing.
            assert!(obj.has_custom_property(access, "class_id")?);
            assert!(!obj.has_custom_property(access, "missing")?);
            let keys = obj.custom_property_keys(access)?;
            for k in ["class_id", "mass", "label", "bbox", "flag"] {
                assert!(keys.iter().any(|s| s == k), "keys missing {k}: {keys:?}");
            }

            // Absent key -> None.
            assert_eq!(obj.custom_property::<i64>(access, "missing")?, None);

            // remove_custom_property is idempotent and reports prior presence.
            assert!(obj.remove_custom_property(access, "flag")?); // was present
            assert!(!obj.remove_custom_property(access, "flag")?); // now absent
            assert!(!obj.has_custom_property(access, "flag")?);

            // Blanket impl reaches a second datablock: the active Scene.
            let scene = blr::bpy::context::scene(py)?.expect("context scene");
            scene.set_custom_property(access, "render_id", 42_i64)?;

            // Tier-1 nullable context accessor: `area` is unset without a UI area context (e.g.
            // `bpy` as a module / `--background`), and reads back as Ok(None) — previously an
            // extraction Err on Python None. (`window`/`screen` are populated in bpy-as-module, so
            // `area` is the reliably-None member to prove the None -> Ok(None) path here.)
            assert!(
                blr::bpy::context::area(py)?.is_none(),
                "context.area must be None without a UI area context"
            );
            assert_eq!(scene.custom_property::<i64>(access, "render_id")?, Some(42));

            Ok(())
        })
    }
}
