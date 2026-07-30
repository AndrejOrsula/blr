//! Live force-field round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::Python;

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let obj = Object::new_empty(py, [0.0; 3], [0.0; 3]).unwrap();
        assert!(obj.force_field(py).unwrap().is_none());

        let field = obj
            .set_force_field(
                py,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Wind)
                    .strength(5.0),
            )
            .unwrap();
        assert!(matches!(
            field.r#type(py).unwrap(),
            FieldSettings_type::Wind
        ));
        assert_eq!(field.strength(py).unwrap(), 5.0);
        assert!(obj.force_field(py).unwrap().is_some());

        obj.clear_force_field(py).unwrap();
        assert!(matches!(
            obj.force_field(py).unwrap().unwrap().r#type(py).unwrap(),
            FieldSettings_type::None
        ));
    });
}
