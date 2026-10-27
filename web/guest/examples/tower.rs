use blr::domain::MeshPrimitive;
use blr::domain::MeshRecipe;
use blr::domain::PrimitiveFill;
use blr::domain::RecipeError;
use blr::domain::SceneRecipe;

/// Builds the tower example as a [`SceneRecipe`].
/// Returns [`RecipeError`] if any recipe fails validation.
pub fn scene() -> Result<SceneRecipe, RecipeError> {
    let mut scene = SceneRecipe::new();
    scene.add(
        MeshRecipe::new(
            "foundation",
            MeshPrimitive::Cube {
                size: 3.4,
                calc_uvs: true,
            },
        )
        .with_location([0.0, 0.0, 0.35])
        .with_scale([1.0, 1.0, 0.2])
        .with_color([0.22, 0.28, 0.38, 1.0]),
    )?;

    scene.try_extend((0..7).map(|floor| {
        let height = 0.8 + f64::from(floor) * 0.72;
        let width = 2.7 - f64::from(floor) * 0.24;
        MeshRecipe::new(
            format!("tower floor {floor}"),
            MeshPrimitive::Cube {
                size: 1.0,
                calc_uvs: true,
            },
        )
        .with_location([0.0, 0.0, height])
        .with_scale([width, width, 0.34])
        .with_color([
            0.32 + f64::from(floor) * 0.045,
            0.48 + f64::from(floor) * 0.025,
            0.78 - f64::from(floor) * 0.055,
            1.0,
        ])
    }))?;

    scene.add(
        MeshRecipe::new(
            "roof",
            MeshPrimitive::Cone {
                vertices: 8,
                radius1: 1.05,
                radius2: 0.0,
                depth: 1.5,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true,
            },
        )
        .with_location([0.0, 0.0, 6.7])
        .with_color([0.92, 0.37, 0.12, 1.0]),
    )?;
    Ok(scene)
}
