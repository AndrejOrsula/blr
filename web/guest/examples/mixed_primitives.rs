use blr::domain::MeshPrimitive;
use blr::domain::MeshRecipe;
use blr::domain::PrimitiveFill;
use blr::domain::RecipeError;
use blr::domain::SceneRecipe;
use blr::domain::TorusRadii;

pub fn scene() -> Result<SceneRecipe, RecipeError> {
    let mut scene = SceneRecipe::new();
    scene.try_extend([
        MeshRecipe::new(
            "ground",
            MeshPrimitive::Plane {
                size: 9.0,
                calc_uvs: true,
            },
        )
        .with_location([0.0, 0.0, -0.18])
        .with_color([0.16, 0.22, 0.27, 1.0]),
        MeshRecipe::new(
            "beacon base",
            MeshPrimitive::Cube {
                size: 1.1,
                calc_uvs: true,
            },
        )
        .with_location([-2.4, 0.0, 0.45])
        .with_scale([1.0, 1.0, 0.8])
        .with_color([0.8, 0.22, 0.16, 1.0]),
        MeshRecipe::new(
            "beacon globe",
            MeshPrimitive::UvSphere {
                segments: 20,
                ring_count: 12,
                radius: 0.72,
                calc_uvs: true,
            },
        )
        .with_location([-2.4, 0.0, 1.55])
        .with_color([0.98, 0.78, 0.18, 1.0]),
        MeshRecipe::new(
            "column",
            MeshPrimitive::Cylinder {
                vertices: 20,
                radius: 0.58,
                depth: 2.0,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true,
            },
        )
        .with_location([0.0, 0.0, 0.82])
        .with_color([0.18, 0.56, 0.78, 1.0]),
        MeshRecipe::new(
            "spire",
            MeshPrimitive::Cone {
                vertices: 16,
                radius1: 0.86,
                radius2: 0.0,
                depth: 1.7,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true,
            },
        )
        .with_location([0.0, 0.0, 2.68])
        .with_color([0.9, 0.36, 0.16, 1.0]),
        MeshRecipe::new(
            "frustum",
            MeshPrimitive::Cone {
                vertices: 16,
                radius1: 0.72,
                radius2: 0.3,
                depth: 1.5,
                end_fill_type: PrimitiveFill::Ngon,
                calc_uvs: true,
            },
        )
        .with_location([2.35, 0.0, 0.8])
        .with_color([0.68, 0.32, 0.78, 1.0]),
        MeshRecipe::new(
            "ring sculpture",
            MeshPrimitive::Torus {
                major_segments: 32,
                minor_segments: 12,
                radii: TorusRadii::MajorMinor {
                    major_radius: 0.82,
                    minor_radius: 0.14,
                },
                generate_uvs: true,
            },
        )
        .with_location([2.35, 0.0, 1.95])
        .with_rotation([0.65, 0.2, 0.0])
        .with_color([0.16, 0.82, 0.58, 1.0]),
    ])?;
    Ok(scene)
}
