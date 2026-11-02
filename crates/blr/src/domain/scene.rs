//! Owned, transport-neutral recipes for meshes in a scene.
//!
//! Recipes contain values only: they own no Blender handles and create no cleanup leases.

use std::error::Error;
use std::fmt;

use super::MeshPrimitive;
use super::PrimitivePlacement;

/// A named mesh recipe with its primitive, placement, and object display color.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshRecipe {
    /// Name assigned to the mesh object.
    pub name: String,
    /// Blender primitive and its operator inputs.
    pub primitive: MeshPrimitive,
    /// World-space placement of the primitive.
    pub placement: PrimitivePlacement,
    /// Linear RGBA object display color.
    pub color: [f64; 4],
}

impl MeshRecipe {
    /// Creates a recipe with the shared default placement and white object color.
    #[must_use]
    pub fn new(name: impl Into<String>, primitive: MeshPrimitive) -> Self {
        Self {
            name: name.into(),
            primitive,
            placement: PrimitivePlacement::default(),
            color: [1.0; 4],
        }
    }

    /// Sets the primitive placement.
    #[must_use]
    pub fn with_placement(mut self, placement: PrimitivePlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Sets the world-space location, keeping the current rotation and scale.
    #[must_use]
    pub fn with_location(mut self, location: [f64; 3]) -> Self {
        self.placement.location = location;
        self
    }

    /// Sets the XYZ Euler rotation in radians, keeping the current location and scale.
    #[must_use]
    pub fn with_rotation(mut self, rotation: [f64; 3]) -> Self {
        self.placement.rotation = rotation;
        self
    }

    /// Sets the per-axis scale, keeping the current location and rotation.
    #[must_use]
    pub fn with_scale(mut self, scale: [f64; 3]) -> Self {
        self.placement.scale = scale;
        self
    }

    /// Sets the object display color.
    #[must_use]
    pub fn with_color(mut self, color: [f64; 4]) -> Self {
        self.color = color;
        self
    }
}

/// Validation failure while adding a mesh recipe to a scene.
#[must_use]
#[derive(Clone, Debug, PartialEq)]
pub enum RecipeError {
    /// A recipe name is empty.
    EmptyName,
    /// A recipe name contains a NUL byte.
    NameContainsNul {
        /// Name that contains the NUL byte.
        name: String,
    },
    /// Another recipe in this scene already has this name.
    DuplicateName {
        /// Name shared by both recipes.
        name: String,
    },
    /// A placement component is not finite.
    NonFinitePlacement {
        /// Name of the recipe with an invalid placement.
        name: String,
        /// Placement field containing the invalid value.
        field: &'static str,
        /// Component index within that placement field.
        index: usize,
        /// Non-finite component value.
        value: f64,
    },
    /// A color component is non-finite or outside the inclusive 0..=1 range.
    InvalidColor {
        /// Name of the recipe with an invalid color.
        name: String,
        /// Component index in the RGBA color.
        index: usize,
        /// Non-finite or out-of-range component value.
        value: f64,
    },
}

impl fmt::Display for RecipeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyName => f.write_str("mesh recipe name must not be empty"),
            Self::NameContainsNul { name } => {
                write!(f, "mesh recipe name {name:?} contains a NUL byte")
            }
            Self::DuplicateName { name } => {
                write!(f, "mesh recipe name {name:?} is already present")
            }
            Self::NonFinitePlacement {
                name,
                field,
                index,
                value,
            } => write!(
                f,
                "mesh recipe {name:?} has non-finite {field}[{index}] value {value}"
            ),
            Self::InvalidColor { name, index, value } => write!(
                f,
                "mesh recipe {name:?} has invalid color[{index}] value {value}; expected finite 0..=1"
            ),
        }
    }
}

impl Error for RecipeError {}

/// A collection of mesh recipes with unique names.
///
/// Insertion validates only common invariants: names are nonempty, NUL-free, and unique; placement
/// values are finite; and color components are finite values in `0..=1`. Primitive inputs remain
/// unchanged and receive Blender's operator validation during native instantiation. Browser
/// adapters may apply additional limits. This value owns no Blender handles or cleanup leases.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneRecipe {
    meshes: Vec<MeshRecipe>,
}

impl SceneRecipe {
    /// Creates an empty recipe.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Validates common recipe invariants and appends one mesh recipe.
    ///
    /// This does not validate primitive dimensions or geometry against Blender operator bounds.
    ///
    /// # Errors
    ///
    /// Returns [`RecipeError::EmptyName`] or [`RecipeError::NameContainsNul`] for an invalid name,
    /// [`RecipeError::DuplicateName`] when another recipe already uses the name,
    /// [`RecipeError::NonFinitePlacement`] for a non-finite location, rotation, or scale component,
    /// and [`RecipeError::InvalidColor`] for a color component that is non-finite or outside
    /// `0..=1`. The scene is left unchanged on error.
    pub fn add(&mut self, mesh: MeshRecipe) -> Result<&mut Self, RecipeError> {
        validate_name(&mesh.name)?;
        if self
            .meshes
            .iter()
            .any(|existing| existing.name == mesh.name)
        {
            return Err(RecipeError::DuplicateName { name: mesh.name });
        }
        validate_placement(&mesh)?;
        validate_color(&mesh)?;
        self.meshes.push(mesh);
        Ok(self)
    }

    /// Validates and appends every recipe from `meshes` in iteration order, or none of them.
    ///
    /// Each recipe is checked exactly as by [`add`](Self::add), including name uniqueness against
    /// recipes appended earlier in the same call. Iteration stops at the first invalid recipe.
    ///
    /// ```
    /// use blr::domain::{MeshPrimitive, MeshRecipe, SceneRecipe};
    ///
    /// let step = MeshPrimitive::Cube { size: 1.0, calc_uvs: true };
    /// let mut scene = SceneRecipe::new();
    /// scene.try_extend((0..4).map(|level| {
    ///     MeshRecipe::new(format!("step {level}"), step)
    ///         .with_location([0.0, f64::from(level), f64::from(level) * 0.5])
    /// }))?;
    /// assert_eq!(scene.len(), 4);
    /// # Ok::<(), blr::domain::RecipeError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the first error [`add`](Self::add) would report. The scene is then left exactly as
    /// it was before the call, and the remaining recipes are not consumed.
    pub fn try_extend<I>(&mut self, meshes: I) -> Result<&mut Self, RecipeError>
    where
        I: IntoIterator<Item = MeshRecipe>,
    {
        let original_len = self.meshes.len();
        let meshes = meshes.into_iter();
        // Reserving is only an optimization: an unusable size hint falls back to growth on push
        // instead of panicking on capacity overflow.
        let _ = self.meshes.try_reserve(meshes.size_hint().0);
        for mesh in meshes {
            if let Err(error) = self.add(mesh) {
                self.meshes.truncate(original_len);
                return Err(error);
            }
        }
        Ok(self)
    }

    /// Returns the recipes in insertion order.
    #[must_use]
    pub fn meshes(&self) -> &[MeshRecipe] {
        &self.meshes
    }

    /// Returns an iterator over recipes in insertion order.
    ///
    /// The iterator is double-ended, exact-size, and fused. It borrows the scene and does not
    /// clone its recipes.
    pub fn iter(&self) -> std::slice::Iter<'_, MeshRecipe> {
        self.meshes.iter()
    }

    /// Returns the number of mesh recipes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.meshes.len()
    }

    /// Returns whether the scene has no mesh recipes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }
}

impl<'a> IntoIterator for &'a SceneRecipe {
    type Item = &'a MeshRecipe;
    type IntoIter = std::slice::Iter<'a, MeshRecipe>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for SceneRecipe {
    type Item = MeshRecipe;
    type IntoIter = std::vec::IntoIter<MeshRecipe>;

    fn into_iter(self) -> Self::IntoIter {
        self.meshes.into_iter()
    }
}

fn validate_name(name: &str) -> Result<(), RecipeError> {
    if name.is_empty() {
        return Err(RecipeError::EmptyName);
    }
    if name.contains('\0') {
        return Err(RecipeError::NameContainsNul {
            name: name.to_owned(),
        });
    }
    Ok(())
}

fn validate_placement(mesh: &MeshRecipe) -> Result<(), RecipeError> {
    for (field, values) in [
        ("location", &mesh.placement.location),
        ("rotation", &mesh.placement.rotation),
        ("scale", &mesh.placement.scale),
    ] {
        for (index, &value) in values.iter().enumerate() {
            if !value.is_finite() {
                return Err(RecipeError::NonFinitePlacement {
                    name: mesh.name.clone(),
                    field,
                    index,
                    value,
                });
            }
        }
    }
    Ok(())
}

fn validate_color(mesh: &MeshRecipe) -> Result<(), RecipeError> {
    for (index, &value) in mesh.color.iter().enumerate() {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(RecipeError::InvalidColor {
                name: mesh.name.clone(),
                index,
                value,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(name: &str) -> MeshRecipe {
        MeshRecipe::new(
            name,
            MeshPrimitive::Cube {
                size: 2.0,
                calc_uvs: true,
            },
        )
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "the default color is a stored literal, so exact equality is the contract"
    )]
    fn add_appends_valid_mesh_and_returns_scene() {
        let mut scene = SceneRecipe::new();
        let returned = scene
            .add(cube("Cube"))
            .expect("valid cube recipe is accepted");
        assert_eq!(returned.len(), 1);
        assert_eq!(scene.meshes()[0].color, [1.0; 4]);
    }

    #[test]
    fn failed_add_keeps_existing_entries_unchanged() {
        let mut scene = SceneRecipe::new();
        scene
            .add(cube("Cube"))
            .expect("valid cube recipe is accepted");
        let before = scene.clone();
        assert!(scene.add(cube("Cube")).is_err());
        assert_eq!(scene, before);
        assert!(
            scene
                .add(MeshRecipe::new(
                    "",
                    MeshPrimitive::Cube {
                        size: -3.0,
                        calc_uvs: false
                    }
                ))
                .is_err()
        );
        assert_eq!(scene, before);
    }

    #[test]
    fn validates_names_placement_and_color() {
        let mut scene = SceneRecipe::new();
        assert_eq!(
            scene.add(cube("bad\0name")),
            Err(RecipeError::NameContainsNul {
                name: "bad\0name".into()
            })
        );
        assert!(matches!(
            scene.add(cube("offset").with_placement(PrimitivePlacement {
                location: [f64::INFINITY, 0.0, 0.0],
                ..PrimitivePlacement::default()
            })),
            Err(RecipeError::NonFinitePlacement {
                field: "location",
                index: 0,
                ..
            })
        ));
        assert!(matches!(
            scene.add(cube("color").with_color([0.0, f64::NAN, 0.0, 1.0])),
            Err(RecipeError::InvalidColor { index: 1, .. })
        ));
        assert!(matches!(
            scene.add(cube("range").with_color([0.0, 1.01, 0.0, 1.0])),
            Err(RecipeError::InvalidColor { index: 1, .. })
        ));
        assert!(scene.is_empty());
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
            assert!(Error::source(&error).is_none());
        }
        assert_eq!(scene.len(), 1);
    }

    #[test]
    fn retains_native_valid_values_without_browser_limits() {
        let mut scene = SceneRecipe::new();
        let long_name = format!("{}é", "x".repeat(127));
        assert!(long_name.len() > 128);
        scene
            .add(
                MeshRecipe::new(
                    long_name,
                    MeshPrimitive::Circle {
                        vertices: 3,
                        radius: 2000.0,
                        fill_type: super::super::PrimitiveFill::Ngon,
                        calc_uvs: false,
                    },
                )
                .with_placement(PrimitivePlacement {
                    scale: [0.0, 1.0, 1.0],
                    ..PrimitivePlacement::default()
                }),
            )
            .expect("native-valid recipe is accepted");
        assert_eq!(scene.len(), 1);
    }
}
