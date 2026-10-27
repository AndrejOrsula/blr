//! Private adapter from the shared native recipe values to browser scene commands.
//!
//! This module is compiled only into the browser's private `blr` helper artifact. It does not
//! provide native Blender handles or widen the scene-command v1 protocol.

#[path = "../../crates/blr/src/domain/primitives.rs"]
#[expect(
    dead_code,
    reason = "the browser adapter uses only part of the shared native domain module"
)]
mod primitives;
pub use primitives::{MeshPrimitive, PrimitiveFill, PrimitivePlacement, TorusRadii};
#[path = "../../crates/blr/src/domain/scene.rs"]
mod recipes;

/// Shared, transport-neutral recipe values.
pub mod domain {
    pub use super::recipes::{MeshRecipe, RecipeError, SceneRecipe};
    pub use super::{MeshPrimitive, PrimitiveFill, PrimitivePlacement, TorusRadii};
}

#[path = "blr_demo.rs"]
mod legacy;

// Preserve the old helper paths used by saved full-program drafts (`blr::Scene`, etc.).
pub use legacy::{Error, Object, Scene};

/// Conversion to the browser's existing scene-command v1 representation.
pub mod browser {
    use super::domain::{MeshPrimitive, MeshRecipe, PrimitiveFill, SceneRecipe, TorusRadii};
    use super::legacy;
    use super::Error;

    /// Validates and serializes a native scene recipe using the existing v1 wire format.
    pub fn to_json(scene: &SceneRecipe) -> Result<String, Error> {
        to_legacy_scene(scene)?.to_json()
    }

    /// Emits one validated scene-command v1 document using the legacy helper's stdout envelope.
    pub fn submit(scene: &SceneRecipe) -> Result<(), Error> {
        to_legacy_scene(scene)?.emit()
    }

    fn to_legacy_scene(scene: &SceneRecipe) -> Result<legacy::Scene, Error> {
        let mut output = legacy::Scene::new();
        for mesh in scene.meshes() {
            output.add(to_legacy_object(mesh)?)?;
        }
        Ok(output)
    }

    fn to_legacy_object(mesh: &MeshRecipe) -> Result<legacy::Object, Error> {
        let placement = mesh.placement;
        let object = match mesh.primitive {
            MeshPrimitive::Cube { size, calc_uvs } => {
                require_uvs(calc_uvs)?;
                legacy::Object::cube(mesh.name.clone(), size)
            }
            MeshPrimitive::Plane { size, calc_uvs } => {
                require_uvs(calc_uvs)?;
                legacy::Object::plane(mesh.name.clone(), size)
            }
            MeshPrimitive::UvSphere {
                segments,
                ring_count,
                radius,
                calc_uvs,
            } => {
                require_uvs(calc_uvs)?;
                let mut object = legacy::Object::sphere(mesh.name.clone(), radius);
                if segments != 16 {
                    object = object.segments(segments);
                }
                if ring_count != 8 {
                    object = object.rings(ring_count);
                }
                object
            }
            MeshPrimitive::Cylinder {
                vertices,
                radius,
                depth,
                end_fill_type,
                calc_uvs,
            } => {
                require_uvs(calc_uvs)?;
                require_ngon(end_fill_type)?;
                let object = legacy::Object::cylinder(mesh.name.clone(), radius, depth);
                if vertices == 32 {
                    object
                } else {
                    object.segments(vertices)
                }
            }
            MeshPrimitive::Cone {
                vertices,
                radius1,
                radius2,
                depth,
                end_fill_type,
                calc_uvs,
            } => {
                require_uvs(calc_uvs)?;
                require_ngon(end_fill_type)?;
                let mut object = legacy::Object::cone(mesh.name.clone(), radius1, depth);
                if radius2 != 0.0 {
                    object = object.bottom_radius(radius2);
                }
                if vertices != 32 {
                    object = object.segments(vertices);
                }
                object
            }
            MeshPrimitive::Torus {
                major_segments,
                minor_segments,
                radii:
                    TorusRadii::MajorMinor {
                        major_radius,
                        minor_radius,
                    },
                generate_uvs,
            } => {
                require_uvs(generate_uvs)?;
                let mut object =
                    legacy::Object::torus(mesh.name.clone(), major_radius, minor_radius);
                if major_segments != 32 {
                    object = object.major_segments(major_segments);
                }
                if minor_segments != 12 {
                    object = object.minor_segments(minor_segments);
                }
                object
            }
            MeshPrimitive::Torus {
                radii: TorusRadii::ExteriorInterior { .. },
                ..
            } => {
                return Err(Error::Invalid(
                    "browser adapter does not support torus exterior/interior radii",
                ));
            }
            MeshPrimitive::Circle { .. } => {
                return Err(Error::Invalid(
                    "browser adapter does not support circle primitives",
                ));
            }
            MeshPrimitive::Grid { .. } => {
                return Err(Error::Invalid(
                    "browser adapter does not support grid primitives",
                ));
            }
            MeshPrimitive::IcoSphere { .. } => {
                return Err(Error::Invalid(
                    "browser adapter does not support icosphere primitives",
                ));
            }
            MeshPrimitive::Monkey { .. } => {
                return Err(Error::Invalid(
                    "browser adapter does not support monkey primitives",
                ));
            }
        };
        Ok(object
            .at(placement.location)
            .rotated(placement.rotation)
            .scaled(placement.scale)
            .colored(mesh.color))
    }

    fn require_uvs(enabled: bool) -> Result<(), Error> {
        if enabled {
            Ok(())
        } else {
            Err(Error::Invalid(
                "browser adapter requires UV generation to be enabled",
            ))
        }
    }

    fn require_ngon(fill: PrimitiveFill) -> Result<(), Error> {
        if fill == PrimitiveFill::Ngon {
            Ok(())
        } else {
            Err(Error::Invalid(
                "browser adapter supports only n-gon primitive fills",
            ))
        }
    }
}
