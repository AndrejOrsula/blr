//! Signed XYZ axis direction for Blender operator arguments.
use crate::{BlError, result::Result};
use std::fmt;

/// Signed axis direction used in IO operator arguments such as `forward_axis`/`up_axis`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectionXYZ {
    /// Positive X axis (`"X"`).
    PosX,
    /// Positive Y axis (`"Y"`).
    PosY,
    /// Positive Z axis (`"Z"`).
    PosZ,
    /// Negative X axis (`"-X"` / `"NEGATIVE_X"` as axis-enum).
    NegX,
    /// Negative Y axis (`"-Y"` / `"NEGATIVE_Y"` as axis-enum).
    NegY,
    /// Negative Z axis (`"-Z"` / `"NEGATIVE_Z"` as axis-enum).
    NegZ,
}

impl DirectionXYZ {
    /// Identifier accepted by Blender's C++ IO operators (`wm.obj_export`/`wm.obj_import`,
    /// `wm.ply_export`, `wm.stl_export`/`wm.stl_import`), whose `forward_axis`/`up_axis` enums
    /// spell the negative axes `NEGATIVE_X` rather than the FBX/legacy `-X` form that [`Display`]
    /// (and so [`IntoPyObject`]) emits.
    ///
    /// [`Display`]: std::fmt::Display
    /// [`IntoPyObject`]: pyo3::IntoPyObject
    #[must_use]
    pub fn as_axis_enum(&self) -> &'static str {
        match self {
            Self::PosX => "X",
            Self::PosY => "Y",
            Self::PosZ => "Z",
            Self::NegX => "NEGATIVE_X",
            Self::NegY => "NEGATIVE_Y",
            Self::NegZ => "NEGATIVE_Z",
        }
    }
}

impl TryFrom<&str> for DirectionXYZ {
    type Error = BlError;

    fn try_from(s: &str) -> Result<Self> {
        Ok(match s {
            "X" => Self::PosX,
            "Y" => Self::PosY,
            "Z" => Self::PosZ,
            "-X" => Self::NegX,
            "-Y" => Self::NegY,
            "-Z" => Self::NegZ,
            _ => Err(BlError::ValueError(format!("Invalid axis: {s}")))?,
        })
    }
}

impl fmt::Display for DirectionXYZ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PosX => write!(f, "X"),
            Self::PosY => write!(f, "Y"),
            Self::PosZ => write!(f, "Z"),
            Self::NegX => write!(f, "-X"),
            Self::NegY => write!(f, "-Y"),
            Self::NegZ => write!(f, "-Z"),
        }
    }
}

impl<'py> ::pyo3::FromPyObject<'_, 'py> for DirectionXYZ {
    type Error = ::pyo3::PyErr;
    fn extract(obj: ::pyo3::Borrowed<'_, 'py, ::pyo3::types::PyAny>) -> ::pyo3::PyResult<Self> {
        let s: ::std::string::String = ::pyo3::types::PyAnyMethods::extract(&obj.to_owned())?;
        Self::try_from(s.as_str()).map_err(::std::convert::Into::into)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for DirectionXYZ {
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

impl<'py> ::pyo3::IntoPyObject<'py> for &DirectionXYZ {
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

/// Axis argument for Blender's C++ IO operators (`wm.obj_*`, `wm.ply_*`,
/// `wm.stl_*`), whose `forward_axis`/`up_axis` enums spell negative axes
/// `NEGATIVE_X`. Wrapping a [`DirectionXYZ`] in `AxisEnum` selects that
/// spelling at the type level; a bare `DirectionXYZ` emits the `-X` (FBX) form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisEnum(pub DirectionXYZ);

impl From<DirectionXYZ> for AxisEnum {
    fn from(d: DirectionXYZ) -> Self {
        Self(d)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for AxisEnum {
    type Target = ::pyo3::types::PyString;
    type Output = ::pyo3::Bound<'py, ::pyo3::types::PyString>;
    type Error = ::std::convert::Infallible;
    fn into_pyobject(
        self,
        py: ::pyo3::Python<'py>,
    ) -> ::std::result::Result<Self::Output, Self::Error> {
        ::pyo3::IntoPyObject::into_pyobject(self.0.as_axis_enum(), py)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for &AxisEnum {
    type Target = ::pyo3::types::PyString;
    type Output = ::pyo3::Bound<'py, ::pyo3::types::PyString>;
    type Error = ::std::convert::Infallible;
    fn into_pyobject(
        self,
        py: ::pyo3::Python<'py>,
    ) -> ::std::result::Result<Self::Output, Self::Error> {
        ::pyo3::IntoPyObject::into_pyobject(self.0.as_axis_enum(), py)
    }
}

impl From<DirectionXYZ> for crate::domain::OperatorValue {
    fn from(value: DirectionXYZ) -> Self {
        Self::String(value.to_string())
    }
}

impl From<AxisEnum> for crate::domain::OperatorValue {
    fn from(value: AxisEnum) -> Self {
        Self::String(value.0.as_axis_enum().to_owned())
    }
}

#[cfg(test)]
mod axis_enum_tests {
    use super::*;

    #[test]
    fn axis_enum_wraps_and_reports_cpp_spelling() {
        let a = AxisEnum::from(DirectionXYZ::NegX);
        assert_eq!(a.0.as_axis_enum(), "NEGATIVE_X");
        // DirectionXYZ's own Display stays the FBX form.
        assert_eq!(DirectionXYZ::NegX.to_string(), "-X");
        assert_eq!(
            crate::domain::OperatorValue::from(DirectionXYZ::NegX),
            crate::domain::OperatorValue::String("-X".to_owned())
        );
        assert_eq!(
            crate::domain::OperatorValue::from(a),
            crate::domain::OperatorValue::String("NEGATIVE_X".to_owned())
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_xyz_string_roundtrip() {
        for v in [
            DirectionXYZ::PosX,
            DirectionXYZ::PosY,
            DirectionXYZ::PosZ,
            DirectionXYZ::NegX,
            DirectionXYZ::NegY,
            DirectionXYZ::NegZ,
        ] {
            assert_eq!(DirectionXYZ::try_from(v.to_string().as_str()).unwrap(), v);
        }
        assert!(matches!(
            DirectionXYZ::try_from("nonsense"),
            Err(crate::BlError::ValueError(_))
        ));
    }
}
