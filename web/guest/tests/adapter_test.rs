extern crate blr;

use blr::domain::{
    MeshPrimitive as P, MeshRecipe, PrimitiveFill as Fill, PrimitivePlacement as Placement,
    SceneRecipe, TorusRadii,
};

fn recipe(name: impl Into<String>, primitive: P) -> MeshRecipe {
    MeshRecipe::new(name, primitive)
}

#[test]
fn supported_primitives_keep_the_existing_v1_wire_shape() {
    let mut native_values = SceneRecipe::new();
    native_values
        .add(recipe(
            "cube",
            P::Cube {
                size: 1.25,
                calc_uvs: true,
            },
        ))
        .unwrap();
    native_values
        .add(
            recipe(
                "plane",
                P::Plane {
                    size: 2.0,
                    calc_uvs: true,
                },
            )
            .with_placement(Placement {
                location: [1.0, 2.0, 3.0],
                rotation: [0.1, 0.2, 0.3],
                scale: [1.0, 2.0, 1.0],
            })
            .with_color([0.2, 0.4, 0.6, 1.0]),
        )
        .unwrap();
    native_values
        .add(recipe(
            "sphere",
            P::UvSphere {
                segments: 20,
                ring_count: 9,
                radius: 0.75,
                calc_uvs: true,
            },
        ))
        .unwrap();
    native_values
        .add(recipe(
            "cylinder",
            P::Cylinder {
                vertices: 24,
                radius: 0.5,
                depth: 1.5,
                end_fill_type: Fill::Ngon,
                calc_uvs: true,
            },
        ))
        .unwrap();
    native_values
        .add(recipe(
            "frustum",
            P::Cone {
                vertices: 18,
                radius1: 1.0,
                radius2: 0.4,
                depth: 2.0,
                end_fill_type: Fill::Ngon,
                calc_uvs: true,
            },
        ))
        .unwrap();
    native_values
        .add(recipe(
            "torus",
            P::Torus {
                major_segments: 24,
                minor_segments: 10,
                radii: TorusRadii::MajorMinor {
                    major_radius: 1.2,
                    minor_radius: 0.2,
                },
                generate_uvs: true,
            },
        ))
        .unwrap();

    let mut legacy = blr::Scene::new();
    legacy.add(blr::Object::cube("cube", 1.25)).unwrap();
    legacy
        .add(
            blr::Object::plane("plane", 2.0)
                .at([1.0, 2.0, 3.0])
                .rotated([0.1, 0.2, 0.3])
                .scaled([1.0, 2.0, 1.0])
                .colored([0.2, 0.4, 0.6, 1.0]),
        )
        .unwrap();
    legacy
        .add(blr::Object::sphere("sphere", 0.75).segments(20).rings(9))
        .unwrap();
    legacy
        .add(blr::Object::cylinder("cylinder", 0.5, 1.5).segments(24))
        .unwrap();
    legacy
        .add(
            blr::Object::cone("frustum", 1.0, 2.0)
                .bottom_radius(0.4)
                .segments(18),
        )
        .unwrap();
    legacy
        .add(
            blr::Object::torus("torus", 1.2, 0.2)
                .major_segments(24)
                .minor_segments(10),
        )
        .unwrap();

    let json = blr::browser::to_json(&native_values).unwrap();
    assert_eq!(json, legacy.to_json().unwrap());
    assert!(json.contains("\"schema\":\"blr-scene-commands-v1\""));
    assert!(json.contains("\"radius2\":0.4"));
    assert!(json.contains("\"color\":[0.2,0.4,0.6,1]"));
    assert!(json.contains("\"major_segments\":24"));
}

#[test]
fn adapter_rejects_settings_that_v1_cannot_represent() {
    let unsupported = [
        recipe(
            "circle",
            P::Circle {
                vertices: 16,
                radius: 1.0,
                fill_type: Fill::Ngon,
                calc_uvs: true,
            },
        ),
        recipe(
            "cube-no-uvs",
            P::Cube {
                size: 1.0,
                calc_uvs: false,
            },
        ),
        recipe(
            "plane-no-uvs",
            P::Plane {
                size: 2.0,
                calc_uvs: false,
            },
        ),
        recipe(
            "sphere-no-uvs",
            P::UvSphere {
                segments: 16,
                ring_count: 8,
                radius: 1.0,
                calc_uvs: false,
            },
        ),
        recipe(
            "cylinder-no-uvs",
            P::Cylinder {
                vertices: 32,
                radius: 1.0,
                depth: 2.0,
                end_fill_type: Fill::Ngon,
                calc_uvs: false,
            },
        ),
        recipe(
            "cone-no-uvs",
            P::Cone {
                vertices: 32,
                radius1: 1.0,
                radius2: 0.0,
                depth: 2.0,
                end_fill_type: Fill::Ngon,
                calc_uvs: false,
            },
        ),
        recipe(
            "torus-no-uvs",
            P::Torus {
                major_segments: 32,
                minor_segments: 12,
                radii: TorusRadii::MajorMinor {
                    major_radius: 1.0,
                    minor_radius: 0.25,
                },
                generate_uvs: false,
            },
        ),
        recipe(
            "cylinder-open",
            P::Cylinder {
                vertices: 32,
                radius: 1.0,
                depth: 2.0,
                end_fill_type: Fill::Nothing,
                calc_uvs: true,
            },
        ),
        recipe(
            "cone-fan",
            P::Cone {
                vertices: 32,
                radius1: 1.0,
                radius2: 0.0,
                depth: 2.0,
                end_fill_type: Fill::TriFan,
                calc_uvs: true,
            },
        ),
        recipe(
            "exterior-interior-torus",
            P::Torus {
                major_segments: 32,
                minor_segments: 12,
                radii: TorusRadii::ExteriorInterior {
                    exterior_radius: 1.0,
                    interior_radius: 0.5,
                },
                generate_uvs: true,
            },
        ),
        recipe(
            "grid",
            P::Grid {
                x_subdivisions: 2,
                y_subdivisions: 2,
                size: 2.0,
                calc_uvs: true,
            },
        ),
        recipe(
            "icosphere",
            P::IcoSphere {
                subdivisions: 2,
                radius: 1.0,
                calc_uvs: true,
            },
        ),
        recipe(
            "monkey",
            P::Monkey {
                size: 1.0,
                calc_uvs: true,
            },
        ),
    ];
    for mesh in unsupported {
        let mut scene = SceneRecipe::new();
        scene.add(mesh).unwrap();
        assert!(blr::browser::to_json(&scene).is_err());
    }
}

#[test]
fn default_counts_and_zero_cone_tip_keep_legacy_omission() {
    let mut recipes = SceneRecipe::new();
    recipes
        .add(recipe(
            "sphere",
            P::UvSphere {
                segments: 16,
                ring_count: 8,
                radius: 1.0,
                calc_uvs: true,
            },
        ))
        .unwrap();
    recipes
        .add(recipe(
            "cylinder",
            P::Cylinder {
                vertices: 32,
                radius: 1.0,
                depth: 2.0,
                end_fill_type: Fill::Ngon,
                calc_uvs: true,
            },
        ))
        .unwrap();
    recipes
        .add(recipe(
            "cone",
            P::Cone {
                vertices: 32,
                radius1: 1.0,
                radius2: 0.0,
                depth: 2.0,
                end_fill_type: Fill::Ngon,
                calc_uvs: true,
            },
        ))
        .unwrap();
    recipes
        .add(recipe(
            "torus",
            P::Torus {
                major_segments: 32,
                minor_segments: 12,
                radii: TorusRadii::MajorMinor {
                    major_radius: 1.0,
                    minor_radius: 0.25,
                },
                generate_uvs: true,
            },
        ))
        .unwrap();

    let mut legacy = blr::Scene::new();
    legacy.add(blr::Object::sphere("sphere", 1.0)).unwrap();
    legacy
        .add(blr::Object::cylinder("cylinder", 1.0, 2.0))
        .unwrap();
    legacy.add(blr::Object::cone("cone", 1.0, 2.0)).unwrap();
    legacy.add(blr::Object::torus("torus", 1.0, 0.25)).unwrap();

    let json = blr::browser::to_json(&recipes).unwrap();
    assert_eq!(json, legacy.to_json().unwrap());
    for omitted_default in [
        "\"segments\"",
        "\"ring_count\"",
        "\"radius2\"",
        "\"major_segments\"",
        "\"minor_segments\"",
    ] {
        assert!(
            !json.contains(omitted_default),
            "unexpected {omitted_default}"
        );
    }
}

#[test]
fn adapter_enforces_legacy_name_dimension_and_resource_bounds() {
    let mut long_name = SceneRecipe::new();
    long_name
        .add(recipe(
            "x".repeat(129),
            P::Cube {
                size: 1.0,
                calc_uvs: true,
            },
        ))
        .unwrap();
    assert!(blr::browser::to_json(&long_name).is_err());

    let mut bad_dimension = SceneRecipe::new();
    bad_dimension
        .add(recipe(
            "oversized",
            P::Cube {
                size: 1000.001,
                calc_uvs: true,
            },
        ))
        .unwrap();
    assert!(blr::browser::to_json(&bad_dimension).is_err());

    let mut too_many = SceneRecipe::new();
    for index in 0..65 {
        too_many
            .add(recipe(
                format!("cube-{index}"),
                P::Cube {
                    size: 1.0,
                    calc_uvs: true,
                },
            ))
            .unwrap();
    }
    assert!(blr::browser::to_json(&too_many).is_err());

    let mut geometry_limit = SceneRecipe::new();
    for index in 0..25 {
        geometry_limit
            .add(recipe(
                format!("sphere-{index}"),
                P::UvSphere {
                    segments: 64,
                    ring_count: 63,
                    radius: 1.0,
                    calc_uvs: true,
                },
            ))
            .unwrap();
    }
    assert!(blr::browser::to_json(&geometry_limit).is_err());
}

#[test]
fn prior_legacy_helper_api_remains_available() {
    let mut scene = blr::Scene::new();
    scene
        .add(blr::Object::cone("old-draft", 1.0, 2.0).bottom_radius(0.5))
        .unwrap();
    assert_eq!(scene.len(), 1);
    assert!(scene.to_json().unwrap().contains("\"radius2\":0.5"));
}
