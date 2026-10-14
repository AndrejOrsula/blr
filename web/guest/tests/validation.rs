
fn main() {
    let mut scene = blr::Scene::new();
    scene
        .add(blr::Object::cube(
            "quoted \"name\" \\ path\nline\t\u{0001}",
            1.25,
        ))
        .expect("escaped name is valid");
    assert!(scene
        .add(blr::Object::cube("quoted \"name\" \\ path\nline\t\u{0001}", 1.0))
        .is_err());
    assert!(scene.add(blr::Object::cube("nan", f64::NAN)).is_err());
    assert!(scene.add(blr::Object::cube("infinite", f64::INFINITY)).is_err());
    assert!(scene.add(blr::Object::cube("negative", -1.0)).is_err());
    assert!(scene.add(blr::Object::cube("zero", 0.0)).is_err());
    assert!(scene.add(blr::Object::cube("oversized", 1000.000_001)).is_err());
    assert!(scene.add(blr::Object::cube("x".repeat(129), 1.0)).is_err());
    assert!(scene.add(blr::Object::cube("a\0b", 1.0)).is_err());
    assert!(scene.add(blr::Object::cube("é".repeat(65), 1.0)).is_err());
    let mut utf8_boundary = blr::Scene::new();
    utf8_boundary
        .add(blr::Object::cube("é".repeat(64), 1.0))
        .expect("name limit counts UTF-8 bytes");
    assert!(scene
        .add(blr::Object::cube("zero-scale", 1.0).scaled([1.0, 0.0, 1.0]))
        .is_err());
    assert!(scene
        .add(blr::Object::cube("underflow-scale", 1.0).scaled([1.0e-50, 1.0, 1.0]))
        .is_err());
    assert!(scene
        .add(blr::Object::cube("bad-color", 1.0).colored([1.1, 0.0, 0.0, 1.0]))
        .is_err());
    assert!(scene
        .add(blr::Object::cube("nan-color", 1.0).colored([f64::NAN, 0.0, 0.0, 1.0]))
        .is_err());
    assert!(scene
        .add(blr::Object::cube("infinite-location", 1.0).at([f64::INFINITY, 0.0, 0.0]))
        .is_err());
    assert!(scene
        .add(blr::Object::cube("oversized-rotation", 1.0).rotated([0.0, 1000.000_001, 0.0]))
        .is_err());
    assert!(scene
        .add(blr::Object::sphere("bad-segments", 1.0).segments(2))
        .is_err());
    assert!(scene.add(blr::Object::torus("bad-torus", 1.0, 1.0)).is_err());
    assert!(scene
        .add(blr::Object::cube("cube-with-segments", 1.0).segments(8))
        .is_err());
    assert!(scene
        .add(blr::Object::cube("cube-with-rings", 1.0).rings(8))
        .is_err());
    assert!(scene
        .add(blr::Object::sphere("sphere-with-bottom-radius", 1.0).bottom_radius(0.5))
        .is_err());
    assert!(scene
        .add(blr::Object::cylinder("cylinder-with-rings", 1.0, 2.0).rings(8))
        .is_err());
    assert!(scene
        .add(blr::Object::torus("torus-with-sphere-segments", 1.0, 0.2).segments(12))
        .is_err());
    assert!(scene
        .add(blr::Object::torus("out-of-bounds torus", 1000.0, 999.0).scaled([1000.0; 3]),)
        .is_err());
    assert!(scene
        .add(blr::Object::cylinder("bad depth", 1.0, f64::INFINITY))
        .is_err());
    assert!(scene
        .add(blr::Object::cone("negative tip", 1.0, 2.0).bottom_radius(-0.1))
        .is_err());
    assert!(scene
        .add(blr::Object::sphere("too many sphere segments", 1.0).segments(65))
        .is_err());
    assert!(scene
        .add(blr::Object::cylinder("too many cylinder segments", 1.0, 2.0).segments(129))
        .is_err());
    assert!(scene
        .add(blr::Object::torus("too many torus segments", 1.0, 0.2).major_segments(65))
        .is_err());

    let mut minimum_feature_boundary = blr::Scene::new();
    for object in [
        blr::Object::cube("cube feature edge", 1.0).scaled([1.0e-4, 1.0, 1.0]),
        blr::Object::plane("plane feature edge", 1.0e-4),
        blr::Object::sphere("sphere feature edge", 1.0e-4),
        blr::Object::cylinder("cylinder feature edge", 1.0, 1.0e-4),
        blr::Object::cone("cone feature edge", 1.0e-4, 1.0),
        blr::Object::torus("torus feature edge", 1.0, 1.0e-4),
    ] {
        minimum_feature_boundary
            .add(object)
            .expect("inclusive 0.0001 feature boundary is valid");
    }
    assert_eq!(minimum_feature_boundary.len(), 6);
    for object in [
        blr::Object::cube("cube feature under", 1.0).scaled([0.000_099, 1.0, 1.0]),
        blr::Object::plane("plane feature under", 0.000_099),
        blr::Object::sphere("sphere feature under", 0.000_099),
        blr::Object::cylinder("cylinder feature under", 1.0, 0.000_099),
        blr::Object::cone("cone feature under", 0.000_099, 1.0),
        blr::Object::torus("torus feature under", 1.0, 0.000_099),
    ] {
        assert!(minimum_feature_boundary.add(object).is_err());
    }
    assert!(minimum_feature_boundary
        .add(blr::Object::cube("underflow feature", 1.0).scaled([1.0e-50, 1.0, 1.0]))
        .is_err());
    assert_eq!(minimum_feature_boundary.len(), 6);

    scene
        .add(blr::Object::cone("zero-tip", 1.0, 2.0).segments(32))
        .expect("zero-tip cone is valid");
    assert_eq!(scene.estimated_geometry(), (41, 74));
    scene
        .add(
            blr::Object::cone("frustum", 1.0, 2.0)
                .bottom_radius(0.5)
                .segments(32),
        )
        .expect("cone frustum is valid");
    assert_eq!(scene.estimated_geometry(), (105, 198));
    scene
        .add(
            blr::Object::sphere("world bound edge", 1000.0)
                .scaled([999.0; 3])
                .at([1000.0, 0.0, 0.0]),
        )
        .expect("inclusive world bound is valid");
    assert_eq!(scene.estimated_geometry(), (235, 454));
    assert!(scene
        .add(
            blr::Object::sphere("world bound over", 1000.0)
                .scaled([999.0; 3])
                .at([1000.000_001, 0.0, 0.0]),
        )
        .is_err());
    assert_eq!(scene.len(), 4);

    let mut too_many_objects = blr::Scene::new();
    for index in 0..64 {
        too_many_objects
            .add(blr::Object::cube(format!("object-{index}"), 1.0))
            .expect("first 64 objects fit");
    }
    assert!(too_many_objects
        .add(blr::Object::cube("object-64", 1.0))
        .is_err());

    let mut too_much_geometry = blr::Scene::new();
    for index in 0..24 {
        too_much_geometry
            .add(
                blr::Object::sphere(format!("dense-{index}"), 1.0)
                    .segments(64)
                    .rings(63),
            )
            .expect("first 24 dense spheres fit");
    }
    assert_eq!(too_much_geometry.estimated_geometry(), (96_816, 193_536));
    assert!(too_much_geometry
        .add(blr::Object::sphere("dense-24", 1.0).segments(64).rings(63))
        .is_err());
    assert_eq!(too_much_geometry.len(), 24);

    let command = scene.to_json().expect("bounded command encodes");
    assert_eq!(
        command,
        scene.to_json().expect("same scene encodes identically")
    );
    assert!(command.len() <= 256 * 1024);
    scene.emit().expect("valid command emits");
}
