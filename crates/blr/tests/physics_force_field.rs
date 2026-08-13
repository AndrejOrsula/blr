//! Live force-field round-trip (`#[ignore]`: needs a bpy runtime).
use blr::prelude::*;
use pyo3::Python;

#[test]
#[ignore = "requires a Blender runtime"]
fn force_field_round_trip() {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py).unwrap();
        let access = session.access(py).unwrap();
        let obj = Object::new_empty(access, [0.0; 3], [0.0; 3]).unwrap();
        assert!(obj.force_field(access).unwrap().is_none());

        let field = obj
            .set_force_field(
                access,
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
        assert!(obj.force_field(access).unwrap().is_some());

        let updated = obj
            .set_force_field(
                access,
                &ForceFieldSpec::default()
                    .kind(FieldSettings_type::Force)
                    .strength(7.0),
            )
            .unwrap();
        assert!(matches!(
            updated.r#type(py).unwrap(),
            FieldSettings_type::Force
        ));
        assert_eq!(updated.strength(py).unwrap(), 7.0);

        obj.clear_force_field(access).unwrap();
        assert!(matches!(
            obj.force_field(access)
                .unwrap()
                .unwrap()
                .r#type(py)
                .unwrap(),
            FieldSettings_type::None
        ));
    });
}
