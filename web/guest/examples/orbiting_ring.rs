use std::f64::consts::TAU;

use blr::domain::MeshPrimitive;
use blr::domain::MeshRecipe;
use blr::domain::RecipeError;
use blr::domain::SceneRecipe;
use blr::domain::TorusRadii;

/// Builds a [`SceneRecipe`] with a central star, tilted orbit ring, and eight moons.
///
/// # Errors
///
/// Returns a [`RecipeError`] if adding a scene mesh fails.
pub fn scene() -> Result<SceneRecipe, RecipeError> {
    let mut scene = SceneRecipe::new();
    scene
        .add(
            MeshRecipe::new(
                "central star",
                MeshPrimitive::UvSphere {
                    segments: 24,
                    ring_count: 12,
                    radius: 0.92,
                    calc_uvs: true,
                },
            )
            .with_color([1.0, 0.48, 0.08, 1.0]),
        )?
        .add(
            MeshRecipe::new(
                "tilted orbit",
                MeshPrimitive::Torus {
                    major_segments: 48,
                    minor_segments: 10,
                    radii: TorusRadii::MajorMinor {
                        major_radius: 2.15,
                        minor_radius: 0.07,
                    },
                    generate_uvs: true,
                },
            )
            .with_rotation([0.28, 0.16, 0.0])
            .with_color([0.16, 0.68, 0.88, 1.0]),
        )?
        .try_extend((0..8).map(|moon| {
            let angle = TAU * f64::from(moon) / 8.0;
            MeshRecipe::new(
                format!("moon {moon}"),
                MeshPrimitive::UvSphere {
                    segments: 12,
                    ring_count: 8,
                    radius: 0.2 + f64::from(moon % 3) * 0.045,
                    calc_uvs: true,
                },
            )
            .with_location([2.15 * angle.cos(), 2.15 * angle.sin(), 0.0])
            .with_color([0.38, 0.78 - f64::from(moon) * 0.035, 0.42, 1.0])
        }))?;
    Ok(scene)
}
