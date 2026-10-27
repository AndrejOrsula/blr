use blr::domain::MeshPrimitive;
use blr::domain::MeshRecipe;
use blr::domain::RecipeError;
use blr::domain::SceneRecipe;

/// Builds a [`SceneRecipe`] for an 8 by 8 procedural wave heightfield.
///
/// # Errors
///
/// Returns [`RecipeError`] if any tile recipe fails validation.
pub fn scene() -> Result<SceneRecipe, RecipeError> {
    let cells = 8;
    let tiles = (0..cells * cells).map(|cell| {
        let (x, y) = (cell / cells, cell % cells);
        let fraction_x = f64::from(x) / f64::from(cells - 1);
        let fraction_y = f64::from(y) / f64::from(cells - 1);
        let wave = (fraction_x * 9.0).sin() * (fraction_y * 8.0).cos();
        let height = 0.34 + (wave + 1.0) * 0.44;
        MeshRecipe::new(
            format!("tile {x}-{y}"),
            MeshPrimitive::Cube {
                size: 1.0,
                calc_uvs: true,
            },
        )
        .with_location([f64::from(x) - 3.5, f64::from(y) - 3.5, height * 0.5])
        .with_scale([0.47, 0.47, height * 0.5])
        .with_color([
            0.13 + fraction_x * 0.18,
            0.3 + fraction_y * 0.42,
            0.19 + (wave + 1.0) * 0.12,
            1.0,
        ])
    });

    let mut scene = SceneRecipe::new();
    scene.try_extend(tiles)?;
    Ok(scene)
}
