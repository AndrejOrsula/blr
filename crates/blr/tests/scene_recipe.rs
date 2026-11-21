//! Native scene recipe tests. Run ignored cases one per process in the qualified Blender runtime.

#[cfg(test)]
mod iteration_tests {
    use blr::domain::{MeshPrimitive, MeshRecipe, SceneRecipe};
    use std::iter::FusedIterator;
    use std::ptr;

    #[must_use]
    fn cube(name: impl Into<String>) -> MeshRecipe {
        MeshRecipe::new(
            name,
            MeshPrimitive::Cube {
                size: 1.0,
                calc_uvs: false,
            },
        )
    }

    fn assert_standard_iterator<I: DoubleEndedIterator + ExactSizeIterator + FusedIterator>(_: &I) {
    }

    #[must_use]
    fn names<'a>(recipes: impl IntoIterator<Item = &'a MeshRecipe>) -> Vec<&'a str> {
        recipes
            .into_iter()
            .map(|recipe| recipe.name.as_str())
            .collect()
    }

    fn into_owned_iter<I: IntoIterator<Item = MeshRecipe>>(recipes: I) -> I::IntoIter {
        recipes.into_iter()
    }

    #[test]
    fn borrowed_iteration_preserves_order_and_slice_identity() {
        let mut scene = SceneRecipe::new();
        scene.add(cube("first")).expect("first recipe is valid");
        scene.add(cube("middle")).expect("middle recipe is valid");
        scene.add(cube("last")).expect("last recipe is valid");

        assert_eq!(names(&scene), ["first", "middle", "last"]);

        let recipes = scene.meshes();
        let mut iter = scene.iter();
        assert_standard_iterator(&iter);
        assert!(
            ptr::eq(
                iter.next().expect("first and middle recipes remain"),
                ptr::from_ref(&recipes[0])
            ),
            "front iteration returns the first recipe by reference"
        );
        assert!(
            ptr::eq(
                iter.next_back().expect("last recipe remains"),
                ptr::from_ref(&recipes[2])
            ),
            "back iteration returns the last recipe by reference"
        );
        assert!(
            ptr::eq(
                iter.next().expect("middle recipe remains"),
                ptr::from_ref(&recipes[1])
            ),
            "front iteration returns the middle recipe by reference"
        );
        assert_eq!(iter.len(), 0);
        assert!(
            iter.next().is_none(),
            "exhausted borrowed iterator has no front item"
        );
        assert!(
            iter.next_back().is_none(),
            "exhausted borrowed iterator has no back item"
        );
    }

    #[test]
    fn owned_iteration_moves_recipes_in_order() {
        let first_name = String::from("owned-first");
        let first_buffer = first_name.as_ptr();
        let mut scene = SceneRecipe::new();
        scene
            .add(cube(first_name))
            .expect("first owned recipe is valid");
        scene
            .add(cube("owned-last"))
            .expect("last owned recipe is valid");

        let mut iter = into_owned_iter(scene);
        assert_standard_iterator(&iter);
        let first = iter.next().expect("first owned recipe remains");
        assert_eq!(first.name, "owned-first");
        assert_eq!(first.name.as_ptr(), first_buffer);
        assert_eq!(
            iter.next_back().expect("last owned recipe remains").name,
            "owned-last"
        );
        assert_eq!(iter.len(), 0);
        assert!(
            iter.next().is_none(),
            "exhausted owned iterator has no next item"
        );
    }
}

#[cfg(test)]
mod authoring_tests {
    use blr::domain::{MeshPrimitive, MeshRecipe, PrimitivePlacement, RecipeError, SceneRecipe};
    use std::{error, iter};

    #[must_use]
    fn cube(name: impl Into<String>) -> MeshRecipe {
        MeshRecipe::new(
            name,
            MeshPrimitive::Cube {
                size: 1.0,
                calc_uvs: true,
            },
        )
    }

    #[must_use]
    fn names(scene: &SceneRecipe) -> Vec<&str> {
        scene.iter().map(|recipe| recipe.name.as_str()).collect()
    }

    #[test]
    fn placement_setters_match_the_struct_literal() {
        let literal = cube("literal").with_placement(PrimitivePlacement {
            location: [1.0, -2.0, 0.35],
            rotation: [0.25, 0.0, -0.5],
            scale: [2.0, 2.0, 0.5],
        });
        let chained = cube("literal")
            .with_scale([2.0, 2.0, 0.5])
            .with_location([1.0, -2.0, 0.35])
            .with_rotation([0.25, 0.0, -0.5]);
        assert_eq!(chained, literal);

        let partial = cube("partial").with_location([0.0, 0.0, 3.0]);
        assert_eq!(
            partial.placement,
            PrimitivePlacement {
                location: [0.0, 0.0, 3.0],
                ..PrimitivePlacement::default()
            }
        );
    }

    #[test]
    fn try_extend_appends_in_order_and_chains() {
        let mut scene = SceneRecipe::new();
        scene
            .add(cube("base"))
            .expect("base recipe is valid")
            .try_extend((0..3).map(|level| {
                cube(format!("level {level}")).with_location([0.0, 0.0, f64::from(level)])
            }))
            .expect("level recipes are valid")
            .add(cube("top"))
            .expect("top recipe is valid");
        assert_eq!(
            names(&scene),
            ["base", "level 0", "level 1", "level 2", "top"]
        );
        assert_eq!(
            scene.meshes()[2],
            cube("level 1").with_location([0.0, 0.0, 1.0])
        );

        scene
            .try_extend(iter::empty())
            .expect("empty batch is valid");
        assert_eq!(scene.len(), 5);
    }

    #[test]
    fn try_extend_is_all_or_nothing() {
        let mut scene = SceneRecipe::new();
        scene
            .add(cube("existing"))
            .expect("existing recipe is valid");
        let before = scene.clone();

        let duplicate_within_batch = [cube("a"), cube("b"), cube("a")];
        assert_eq!(
            scene.try_extend(duplicate_within_batch),
            Err(RecipeError::DuplicateName { name: "a".into() })
        );
        assert_eq!(scene, before);

        let duplicate_of_existing = vec![cube("c"), cube("existing")];
        assert_eq!(
            scene.try_extend(duplicate_of_existing),
            Err(RecipeError::DuplicateName {
                name: "existing".into()
            })
        );
        assert_eq!(scene, before);

        let invalid_color = [cube("d"), cube("e").with_color([0.0, 2.0, 0.0, 1.0])];
        assert!(
            matches!(
                scene.try_extend(invalid_color),
                Err(RecipeError::InvalidColor { index: 1, .. })
            ),
            "invalid color in the second recipe is rejected"
        );
        assert_eq!(scene, before);

        // A rejected batch leaves its names free for a later valid insertion.
        scene
            .try_extend([cube("a"), cube("d")])
            .expect("rejected names remain available");
        assert_eq!(names(&scene), ["existing", "a", "d"]);
    }

    #[test]
    fn try_extend_stops_consuming_at_the_first_error() {
        let mut pulled = 0;
        let mut scene = SceneRecipe::new();
        let result = scene.try_extend(
            ["ok", "", "never"]
                .into_iter()
                .inspect(|_| pulled += 1)
                .map(cube),
        );
        assert_eq!(result, Err(RecipeError::EmptyName));
        assert_eq!(pulled, 2);
        assert!(scene.is_empty(), "failed extension leaves the scene empty");
    }

    #[test]
    fn recipe_error_display_names_each_failure_with_its_fields_and_has_no_source() {
        let mut scene = SceneRecipe::new();
        scene
            .add(cube("Cube"))
            .expect("valid cube recipe is accepted");
        let cases = [
            (cube(""), "mesh recipe name must not be empty"),
            (
                cube("bad\0\"name"),
                r#"mesh recipe name "bad\0\"name" contains a NUL byte"#,
            ),
            (
                cube("Cube"),
                r#"mesh recipe name "Cube" is already present"#,
            ),
            (
                cube("tilted").with_rotation([0.0, 0.0, f64::NAN]),
                r#"mesh recipe "tilted" has non-finite rotation[2] value NaN"#,
            ),
            (
                cube("flat").with_scale([1.0, f64::NEG_INFINITY, 1.0]),
                r#"mesh recipe "flat" has non-finite scale[1] value -inf"#,
            ),
            (
                cube("bright").with_color([0.25, 0.5, 0.75, 1.5]),
                r#"mesh recipe "bright" has invalid color[3] value 1.5; expected finite 0..=1"#,
            ),
            (
                cube("dark").with_color([-0.5, 0.0, 0.0, 1.0]),
                r#"mesh recipe "dark" has invalid color[0] value -0.5; expected finite 0..=1"#,
            ),
        ];
        for (mesh, expected) in cases {
            let error = scene.add(mesh).expect_err("invalid recipe is rejected");
            assert_eq!(error.to_string(), expected);
            assert!(
                error::Error::source(&error).is_none(),
                "recipe validation errors have no source error"
            );
        }
        assert_eq!(scene.len(), 1);
    }
}

#[cfg(test)]
mod tests {
    use blr::domain::{MeshRecipe, SceneRecipe};
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, MeshPrimitive, PrimitivePlacement,
        PyObjectBase, TorusRadii,
    };
    use pyo3::intern;
    use pyo3::prelude::{PyResult, Python};
    use pyo3::types::PyAnyMethods;

    #[must_use]
    fn scene_recipe() -> SceneRecipe {
        let mut recipe = SceneRecipe::new();
        recipe
            .add(
                MeshRecipe::new(
                    "recipe-cube",
                    MeshPrimitive::Cube {
                        size: 2.0,
                        calc_uvs: true,
                    },
                )
                .with_placement(PrimitivePlacement {
                    location: [1.25, -2.5, 3.75],
                    rotation: [0.1, 0.2, -0.3],
                    scale: [2.0, 0.5, 1.5],
                })
                .with_color([0.2, 0.4, 0.7, 0.9]),
            )
            .expect("valid cube recipe");
        recipe
            .add(MeshRecipe::new(
                "recipe-grid",
                MeshPrimitive::Grid {
                    x_subdivisions: 3,
                    y_subdivisions: 4,
                    size: 2.0,
                    calc_uvs: false,
                },
            ))
            .expect("valid grid recipe");
        recipe
            .add(
                MeshRecipe::new(
                    "recipe-torus",
                    MeshPrimitive::Torus {
                        major_segments: 16,
                        minor_segments: 8,
                        radii: TorusRadii::MajorMinor {
                            major_radius: 1.0,
                            minor_radius: 0.25,
                        },
                        generate_uvs: true,
                    },
                )
                .with_placement(PrimitivePlacement {
                    location: [-1.0, 2.0, 0.5],
                    rotation: [0.0, 0.0, 0.25],
                    scale: [2.0, 0.75, 1.5],
                })
                .with_color([0.8, 0.3, 0.1, 1.0]),
            )
            .expect("valid torus recipe");
        recipe
            .add(
                MeshRecipe::new(
                    "recipe-sphere",
                    MeshPrimitive::UvSphere {
                        segments: 18,
                        ring_count: 9,
                        radius: 0.9,
                        calc_uvs: true,
                    },
                )
                .with_placement(PrimitivePlacement {
                    location: [0.5, -0.75, 1.25],
                    rotation: [0.0, 0.4, 0.0],
                    scale: [0.6, 0.8, 1.1],
                }),
            )
            .expect("valid sphere recipe");
        recipe
    }

    fn collection_counts(py: Python<'_>) -> BlResult<(usize, usize)> {
        let data = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?;
        Ok((
            data.getattr(intern!(py, "objects"))?.len()?,
            data.getattr(intern!(py, "meshes"))?.len()?,
        ))
    }

    fn assert_components_close<const N: usize>(
        actual: [f64; N],
        expected: [f64; N],
        tolerance: f64,
        label: &str,
    ) {
        for (index, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() <= tolerance,
                "{label}[{index}]: got {actual}, expected {expected} within {tolerance}"
            );
        }
    }

    #[test]
    #[ignore = "requires live Blender bpy; run with the native Blender test gate"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender recipe scenario checks each instantiated object in sequence"
    )]
    fn instantiate_preserves_order_metadata_native_primitives_and_fresh_identity() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let recipe = scene_recipe();

            let first = recipe.instantiate(access)?;
            assert_eq!(first.len(), 4);
            let names = first
                .iter()
                .map(|object| {
                    object
                        .bind(py)
                        .getattr(intern!(py, "name"))?
                        .extract::<String>()
                })
                .collect::<PyResult<Vec<_>>>()?;
            assert_eq!(
                names,
                [
                    "recipe-cube",
                    "recipe-grid",
                    "recipe-torus",
                    "recipe-sphere"
                ]
            );

            let cube = first[0].bind(py);
            assert_components_close(
                cube.getattr(intern!(py, "location"))?
                    .extract::<[f64; 3]>()?,
                [1.25, -2.5, 3.75],
                1e-6,
                "cube location",
            );
            assert_components_close(
                cube.getattr(intern!(py, "rotation_euler"))?
                    .extract::<[f64; 3]>()?,
                [0.1, 0.2, -0.3],
                1e-6,
                "cube rotation",
            );
            assert_components_close(
                cube.getattr(intern!(py, "scale"))?.extract::<[f64; 3]>()?,
                [2.0, 0.5, 1.5],
                1e-6,
                "cube scale",
            );
            assert_components_close(
                cube.getattr(intern!(py, "color"))?.extract::<[f64; 4]>()?,
                [0.2, 0.4, 0.7, 0.9],
                1e-7,
                "cube color",
            );
            assert_eq!(
                first[1]
                    .bind(py)
                    .getattr(intern!(py, "data"))?
                    .getattr(intern!(py, "vertices"))?
                    .len()?,
                20,
                "the pinned Blender operator returns 20 vertices for x=3, y=4"
            );
            let torus = first[2].bind(py);
            assert_components_close(
                torus.getattr(intern!(py, "scale"))?.extract::<[f64; 3]>()?,
                [2.0, 0.75, 1.5],
                1e-6,
                "torus scale",
            );
            assert_components_close(
                torus.getattr(intern!(py, "color"))?.extract::<[f64; 4]>()?,
                [0.8, 0.3, 0.1, 1.0],
                1e-7,
                "torus color",
            );
            let sphere = first[3].bind(py);
            assert_components_close(
                sphere
                    .getattr(intern!(py, "scale"))?
                    .extract::<[f64; 3]>()?,
                [0.6, 0.8, 1.1],
                1e-6,
                "sphere scale",
            );
            let first_uids = first
                .iter()
                .map(|object| {
                    object
                        .bind(py)
                        .getattr(intern!(py, "session_uid"))?
                        .extract::<i64>()
                })
                .collect::<PyResult<Vec<_>>>()?;

            let second = recipe.instantiate(access)?;
            let second_uids = second
                .iter()
                .map(|object| {
                    object
                        .bind(py)
                        .getattr(intern!(py, "session_uid"))?
                        .extract::<i64>()
                })
                .collect::<PyResult<Vec<_>>>()?;
            assert!(
                first_uids.iter().all(|uid| !second_uids.contains(uid)),
                "fresh instantiation reused session UIDs: first={first_uids:?}, second={second_uids:?}"
            );
            assert_eq!(second.len(), 4);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires live Blender bpy; run with the native Blender test gate"]
    fn later_invalid_primitive_fails_before_any_object_or_mesh_creation() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let before = collection_counts(py)?;
            let mut recipe = SceneRecipe::new();
            recipe
                .add(MeshRecipe::new(
                    "would-have-been-created",
                    MeshPrimitive::Cube {
                        size: 1.0,
                        calc_uvs: true,
                    },
                ))
                .expect("valid first recipe");
            recipe
                .add(MeshRecipe::new(
                    "invalid-later-primitive",
                    MeshPrimitive::Cube {
                        size: f64::NAN,
                        calc_uvs: true,
                    },
                ))
                .expect("primitive inputs receive native preflight during instantiate");

            assert!(
                matches!(recipe.instantiate(access), Err(BlError::ValueError(_))),
                "invalid later primitive fails preflight"
            );
            assert_eq!(collection_counts(py)?, before);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires live Blender bpy; run with the native Blender test gate"]
    fn over_budget_grid_fails_before_any_object_or_mesh_creation() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let before = collection_counts(py)?;
            let mut recipe = SceneRecipe::new();
            recipe
                .add(MeshRecipe::new(
                    "would-have-been-created",
                    MeshPrimitive::Cube {
                        size: 1.0,
                        calc_uvs: true,
                    },
                ))
                .expect("valid first recipe");
            // Each count is inside Blender's own `1..=10_000_000` property range, but the grid
            // would have (524_288 + 1) * (1 + 1) = 1,048,578 vertices, just above the budget.
            recipe
                .add(MeshRecipe::new(
                    "over-budget-grid",
                    MeshPrimitive::Grid {
                        x_subdivisions: 524_288,
                        y_subdivisions: 1,
                        size: 2.0,
                        calc_uvs: false,
                    },
                ))
                .expect("primitive inputs receive native preflight during instantiate");

            let Err(error) = recipe.instantiate(access) else {
                panic!("an over-budget grid must be rejected before dispatch");
            };
            assert!(
                matches!(
                    &error,
                    BlError::ValueError(message)
                        if message.contains("would create 1048578 vertices")
                            && message.contains("grid vertex budget of 1048576")
                ),
                "unexpected error: {error:?}"
            );
            assert_eq!(collection_counts(py)?, before);
            Ok(())
        })
    }
}
