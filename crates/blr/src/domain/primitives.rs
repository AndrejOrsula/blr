//! Shared mesh primitive and placement values.

/// Blender fill choices shared by circles, cones, and cylinders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrimitiveFill {
    /// Leave the boundary open.
    Nothing,
    /// Fill the boundary with one n-gon.
    Ngon,
    /// Fill the boundary with a triangle fan.
    TriFan,
}

impl PrimitiveFill {
    #[must_use]
    pub(crate) const fn as_rna_value(self) -> &'static str {
        match self {
            Self::Nothing => "NOTHING",
            Self::Ngon => "NGON",
            Self::TriFan => "TRIFAN",
        }
    }
}

/// Active torus radius pair. Each variant carries only the pair used by its mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TorusRadii {
    /// Major/minor mode, using a centerline major radius and tube radius.
    MajorMinor {
        /// Radius from the torus center to the tube centerline.
        major_radius: f64,
        /// Tube radius.
        minor_radius: f64,
    },
    /// Exterior/interior mode, using the outer and inner radii of the torus.
    ExteriorInterior {
        /// Radius to the torus exterior.
        exterior_radius: f64,
        /// Radius to the torus interior.
        interior_radius: f64,
    },
}

/// One of Blender's ten mesh primitive kinds, with its operator inputs named.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeshPrimitive {
    /// Circle primitive (`mesh.primitive_circle_add`).
    Circle {
        /// Number of boundary vertices.
        vertices: u32,
        /// Circle radius.
        radius: f64,
        /// Boundary fill mode.
        fill_type: PrimitiveFill,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Cone primitive (`mesh.primitive_cone_add`).
    Cone {
        /// Number of radial vertices.
        vertices: u32,
        /// Radius of the lower end.
        radius1: f64,
        /// Radius of the upper end.
        radius2: f64,
        /// Distance between the ends.
        depth: f64,
        /// End-cap fill mode.
        end_fill_type: PrimitiveFill,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Cube primitive (`mesh.primitive_cube_add`).
    Cube {
        /// Length of each edge.
        size: f64,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Cylinder primitive (`mesh.primitive_cylinder_add`).
    Cylinder {
        /// Number of radial vertices.
        vertices: u32,
        /// Cylinder radius.
        radius: f64,
        /// Cylinder depth.
        depth: f64,
        /// End-cap fill mode.
        end_fill_type: PrimitiveFill,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Grid primitive (`mesh.primitive_grid_add`).
    ///
    /// Blender creates `(x_subdivisions + 1) * (y_subdivisions + 1)` vertices. Creating the
    /// primitive (including through a scene recipe) rejects a grid above the 10,000,000-vertex
    /// grid budget before any Blender state changes, in addition to each count's own
    /// `1..=10_000_000` range.
    Grid {
        /// Number of subdivisions (cells) along X.
        x_subdivisions: u32,
        /// Number of subdivisions (cells) along Y.
        y_subdivisions: u32,
        /// Grid size.
        size: f64,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Icosphere primitive (`mesh.primitive_ico_sphere_add`).
    IcoSphere {
        /// Number of subdivision levels.
        subdivisions: u32,
        /// Sphere radius.
        radius: f64,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Suzanne (monkey) primitive (`mesh.primitive_monkey_add`).
    Monkey {
        /// Primitive size.
        size: f64,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Plane primitive (`mesh.primitive_plane_add`).
    Plane {
        /// Plane size.
        size: f64,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
    /// Torus primitive (`mesh.primitive_torus_add`).
    Torus {
        /// Number of major segments.
        major_segments: u32,
        /// Number of minor segments.
        minor_segments: u32,
        /// Radius pair selecting the torus mode.
        radii: TorusRadii,
        /// Whether to generate UV coordinates.
        generate_uvs: bool,
    },
    /// UV sphere primitive (`mesh.primitive_uv_sphere_add`).
    UvSphere {
        /// Number of longitude segments.
        segments: u32,
        /// Number of latitude rings.
        ring_count: u32,
        /// Sphere radius.
        radius: f64,
        /// Whether to generate UV coordinates.
        calc_uvs: bool,
    },
}

/// Location, Euler rotation, and scale applied to a mesh primitive.
///
/// Primitive operators use world alignment, and rotation components are radians in XYZ Euler
/// order. The default is this crate's convenience choice and does not claim to match Blender's RNA
/// defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrimitivePlacement {
    /// World-space translation.
    pub location: [f64; 3],
    /// Euler XYZ rotation in radians.
    pub rotation: [f64; 3],
    /// Per-axis scale.
    pub scale: [f64; 3],
}

impl Default for PrimitivePlacement {
    fn default() -> Self {
        Self {
            location: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_paths_share_the_same_types() {
        fn old_path(value: MeshPrimitive) -> MeshPrimitive {
            value
        }
        let value = MeshPrimitive::Cube {
            size: 2.0,
            calc_uvs: true,
        };
        let same_type: MeshPrimitive = old_path(value);
        assert_eq!(same_type, value);
    }

    #[test]
    fn primitive_fill_maps_to_blender_values() {
        assert_eq!(PrimitiveFill::Nothing.as_rna_value(), "NOTHING");
        assert_eq!(PrimitiveFill::Ngon.as_rna_value(), "NGON");
        assert_eq!(PrimitiveFill::TriFan.as_rna_value(), "TRIFAN");
    }
}
