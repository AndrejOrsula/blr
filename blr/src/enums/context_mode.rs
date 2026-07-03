//! Blender context (editor) mode enum.
use crate::{result::Result, BlError};
use std::fmt;

/// Active context mode of a 3D viewport; wraps <https://docs.blender.org/api/latest/bpy_types_enum_items/context_mode_items.html>.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextMode {
    /// Edit mode for armature objects.
    EditArmature,
    /// Edit mode for legacy curve objects.
    EditCurve,
    /// Edit mode for hair curve objects.
    EditCurves,
    /// Edit mode for legacy Grease Pencil objects.
    EditGpencil,
    /// Edit mode for Grease Pencil objects (Blender 4.x+).
    EditGreasePencil,
    /// Edit mode for lattice objects.
    EditLattice,
    /// Edit mode for mesh objects.
    EditMesh,
    /// Edit mode for metaball objects.
    EditMetaball,
    /// Edit mode for point cloud objects.
    EditPointcloud,
    /// Edit mode for NURBS surface objects.
    EditSurface,
    /// Edit mode for text (font) objects.
    EditText,
    /// Standard object mode.
    Object,
    /// Draw mode for legacy Grease Pencil objects.
    PaintGpencil,
    /// Draw mode for Grease Pencil objects (Blender 4.x+).
    PaintGreasePencil,
    /// Texture paint mode.
    PaintTexture,
    /// Vertex paint mode.
    PaintVertex,
    /// Weight paint mode.
    PaintWeight,
    /// Particle edit mode.
    Particle,
    /// Pose mode for armature objects.
    Pose,
    /// Sculpt mode for mesh objects.
    Sculpt,
    /// Sculpt mode for hair curve objects.
    SculptCurves,
    /// Sculpt mode for legacy Grease Pencil objects.
    SculptGpencil,
    /// Sculpt mode for Grease Pencil objects (Blender 4.x+).
    SculptGreasePencil,
    /// Vertex paint mode for legacy Grease Pencil objects.
    VertexGpencil,
    /// Vertex paint mode for Grease Pencil objects (Blender 4.x+).
    VertexGreasePencil,
    /// Weight paint mode for legacy Grease Pencil objects.
    WeightGpencil,
    /// Weight paint mode for Grease Pencil objects (Blender 4.x+).
    WeightGreasePencil,
}

impl TryFrom<&str> for ContextMode {
    type Error = BlError;

    fn try_from(s: &str) -> Result<Self> {
        Ok(match s {
            "EDIT_ARMATURE" => Self::EditArmature,
            "EDIT_CURVE" => Self::EditCurve,
            "EDIT_CURVES" => Self::EditCurves,
            "EDIT_GPENCIL" => Self::EditGpencil,
            "EDIT_GREASE_PENCIL" => Self::EditGreasePencil,
            "EDIT_LATTICE" => Self::EditLattice,
            "EDIT_MESH" => Self::EditMesh,
            "EDIT_METABALL" => Self::EditMetaball,
            "EDIT_POINTCLOUD" => Self::EditPointcloud,
            "EDIT_SURFACE" => Self::EditSurface,
            "EDIT_TEXT" => Self::EditText,
            "OBJECT" => Self::Object,
            "PAINT_GPENCIL" => Self::PaintGpencil,
            "PAINT_GREASE_PENCIL" => Self::PaintGreasePencil,
            "PAINT_TEXTURE" => Self::PaintTexture,
            "PAINT_VERTEX" => Self::PaintVertex,
            "PAINT_WEIGHT" => Self::PaintWeight,
            "PARTICLE" => Self::Particle,
            "POSE" => Self::Pose,
            "SCULPT_CURVES" => Self::SculptCurves,
            "SCULPT_GPENCIL" => Self::SculptGpencil,
            "SCULPT_GREASE_PENCIL" => Self::SculptGreasePencil,
            "SCULPT" => Self::Sculpt,
            "VERTEX_GPENCIL" => Self::VertexGpencil,
            "VERTEX_GREASE_PENCIL" => Self::VertexGreasePencil,
            "WEIGHT_GPENCIL" => Self::WeightGpencil,
            "WEIGHT_GREASE_PENCIL" => Self::WeightGreasePencil,
            _ => Err(BlError::ValueError(format!("Unknown context mode: {s}")))?,
        })
    }
}

impl fmt::Display for ContextMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EditArmature => write!(f, "EDIT_ARMATURE"),
            Self::EditCurve => write!(f, "EDIT_CURVE"),
            Self::EditCurves => write!(f, "EDIT_CURVES"),
            Self::EditGpencil => write!(f, "EDIT_GPENCIL"),
            Self::EditGreasePencil => write!(f, "EDIT_GREASE_PENCIL"),
            Self::EditLattice => write!(f, "EDIT_LATTICE"),
            Self::EditMesh => write!(f, "EDIT_MESH"),
            Self::EditMetaball => write!(f, "EDIT_METABALL"),
            Self::EditPointcloud => write!(f, "EDIT_POINTCLOUD"),
            Self::EditSurface => write!(f, "EDIT_SURFACE"),
            Self::EditText => write!(f, "EDIT_TEXT"),
            Self::Object => write!(f, "OBJECT"),
            Self::PaintGpencil => write!(f, "PAINT_GPENCIL"),
            Self::PaintGreasePencil => write!(f, "PAINT_GREASE_PENCIL"),
            Self::PaintTexture => write!(f, "PAINT_TEXTURE"),
            Self::PaintVertex => write!(f, "PAINT_VERTEX"),
            Self::PaintWeight => write!(f, "PAINT_WEIGHT"),
            Self::Particle => write!(f, "PARTICLE"),
            Self::Pose => write!(f, "POSE"),
            Self::Sculpt => write!(f, "SCULPT"),
            Self::SculptCurves => write!(f, "SCULPT_CURVES"),
            Self::SculptGpencil => write!(f, "SCULPT_GPENCIL"),
            Self::SculptGreasePencil => write!(f, "SCULPT_GREASE_PENCIL"),
            Self::VertexGpencil => write!(f, "VERTEX_GPENCIL"),
            Self::VertexGreasePencil => write!(f, "VERTEX_GREASE_PENCIL"),
            Self::WeightGpencil => write!(f, "WEIGHT_GPENCIL"),
            Self::WeightGreasePencil => write!(f, "WEIGHT_GREASE_PENCIL"),
        }
    }
}

impl<'py> ::pyo3::FromPyObject<'_, 'py> for ContextMode {
    type Error = ::pyo3::PyErr;
    fn extract(obj: ::pyo3::Borrowed<'_, 'py, ::pyo3::types::PyAny>) -> ::pyo3::PyResult<Self> {
        let s: ::std::string::String = ::pyo3::types::PyAnyMethods::extract(&obj.to_owned())?;
        Self::try_from(s.as_str()).map_err(::std::convert::Into::into)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for ContextMode {
    type Target = ::pyo3::types::PyString;
    type Output = ::pyo3::Bound<'py, ::pyo3::types::PyString>;
    type Error = ::std::convert::Infallible;
    fn into_pyobject(
        self,
        py: ::pyo3::Python<'py>,
    ) -> ::std::result::Result<Self::Output, Self::Error> {
        ::pyo3::IntoPyObject::into_pyobject(self.to_string(), py)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for &ContextMode {
    type Target = ::pyo3::types::PyString;
    type Output = ::pyo3::Bound<'py, ::pyo3::types::PyString>;
    type Error = ::std::convert::Infallible;
    fn into_pyobject(
        self,
        py: ::pyo3::Python<'py>,
    ) -> ::std::result::Result<Self::Output, Self::Error> {
        ::pyo3::IntoPyObject::into_pyobject((*self).to_string(), py)
    }
}
