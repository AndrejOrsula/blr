//! Signed XYZ axis direction for Blender operator arguments.
use crate::BlError;
use crate::result::Result;
use std::fmt;

/// Signed axis direction for IO operator arguments that spell negative axes `-X`, such as the
/// FBX and X3D `axis_forward`/`axis_up` and FBX bone-axis fields.
///
/// The C++ IO operators' `forward_axis`/`up_axis` fields take [`AxisEnum`] instead, which wraps a
/// `DirectionXYZ` and emits the `NEGATIVE_X` spelling those operators require.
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
    const fn token(self) -> &'static str {
        match self {
            Self::PosX => "X",
            Self::PosY => "Y",
            Self::PosZ => "Z",
            Self::NegX => "-X",
            Self::NegY => "-Y",
            Self::NegZ => "-Z",
        }
    }

    const fn axis_enum_token(self) -> &'static str {
        match self {
            Self::PosX => "X",
            Self::PosY => "Y",
            Self::PosZ => "Z",
            Self::NegX => "NEGATIVE_X",
            Self::NegY => "NEGATIVE_Y",
            Self::NegZ => "NEGATIVE_Z",
        }
    }

    /// Identifier accepted by Blender's C++ IO operators (`wm.obj_export`/`wm.obj_import`,
    /// `wm.ply_export`, `wm.stl_export`/`wm.stl_import`), whose `forward_axis`/`up_axis` enums
    /// spell the negative axes `NEGATIVE_X` rather than the FBX/legacy `-X` form that [`Display`]
    /// (and so [`IntoPyObject`]) emits.
    ///
    /// [`Display`]: std::fmt::Display
    /// [`IntoPyObject`]: pyo3::IntoPyObject
    #[must_use]
    pub fn as_axis_enum(&self) -> &'static str {
        (*self).axis_enum_token()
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

impl std::str::FromStr for DirectionXYZ {
    type Err = BlError;

    fn from_str(s: &str) -> Result<Self> {
        Self::try_from(s)
    }
}

impl fmt::Display for DirectionXYZ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.token())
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
        ::pyo3::IntoPyObject::into_pyobject(self.token(), py)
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
        ::pyo3::IntoPyObject::into_pyobject((*self).token(), py)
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
        ::pyo3::IntoPyObject::into_pyobject(self.0.axis_enum_token(), py)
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
        ::pyo3::IntoPyObject::into_pyobject(self.0.axis_enum_token(), py)
    }
}

impl From<DirectionXYZ> for crate::domain::OperatorValue {
    fn from(value: DirectionXYZ) -> Self {
        Self::String(value.token().to_owned())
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
    use ::pyo3::IntoPyObject as _;
    use ::pyo3::types::{PyAnyMethods as _, PyStringMethods as _};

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

    #[test]
    fn axis_enum_python_conversion_uses_cpp_spelling_for_all_variants() {
        ::pyo3::Python::initialize();
        ::pyo3::Python::attach(|py| {
            for (direction, expected) in [
                (DirectionXYZ::PosX, "X"),
                (DirectionXYZ::PosY, "Y"),
                (DirectionXYZ::PosZ, "Z"),
                (DirectionXYZ::NegX, "NEGATIVE_X"),
                (DirectionXYZ::NegY, "NEGATIVE_Y"),
                (DirectionXYZ::NegZ, "NEGATIVE_Z"),
            ] {
                let owned = AxisEnum::from(direction)
                    .into_pyobject(py)
                    .expect("AxisEnum converts to a Python string");
                let borrowed = (&AxisEnum::from(direction))
                    .into_pyobject(py)
                    .expect("borrowed AxisEnum converts to a Python string");

                assert!(owned.is_instance_of::<::pyo3::types::PyString>());
                assert!(borrowed.is_instance_of::<::pyo3::types::PyString>());
                assert_eq!(
                    owned.to_str().expect("converted axis is valid UTF-8"),
                    expected
                );
                assert_eq!(
                    borrowed.to_str().expect("converted axis is valid UTF-8"),
                    expected
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::pyo3::IntoPyObject as _;
    use ::pyo3::types::{PyAnyMethods as _, PyStringMethods as _};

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
            assert_eq!(
                DirectionXYZ::try_from(v.to_string().as_str())
                    .expect("DirectionXYZ display token parses"),
                v
            );
            assert_eq!(
                v.to_string()
                    .parse::<DirectionXYZ>()
                    .expect("DirectionXYZ string parses"),
                v
            );
        }
        let try_from_error = DirectionXYZ::try_from("nonsense").unwrap_err();
        let from_str_error = "nonsense".parse::<DirectionXYZ>().unwrap_err();
        assert_eq!(from_str_error.to_string(), try_from_error.to_string());
        assert!(matches!(from_str_error, BlError::ValueError(_)));
    }

    #[test]
    fn direction_xyz_python_conversion_roundtrips_all_variants() {
        ::pyo3::Python::initialize();
        ::pyo3::Python::attach(|py| {
            for (direction, expected, axis_expected) in [
                (DirectionXYZ::PosX, "X", "X"),
                (DirectionXYZ::PosY, "Y", "Y"),
                (DirectionXYZ::PosZ, "Z", "Z"),
                (DirectionXYZ::NegX, "-X", "NEGATIVE_X"),
                (DirectionXYZ::NegY, "-Y", "NEGATIVE_Y"),
                (DirectionXYZ::NegZ, "-Z", "NEGATIVE_Z"),
            ] {
                let owned = direction
                    .into_pyobject(py)
                    .expect("DirectionXYZ converts to a Python string");
                let borrowed = (&direction)
                    .into_pyobject(py)
                    .expect("borrowed DirectionXYZ converts to a Python string");

                assert!(owned.is_instance_of::<::pyo3::types::PyString>());
                assert!(borrowed.is_instance_of::<::pyo3::types::PyString>());
                assert_eq!(
                    owned.to_str().expect("converted axis is valid UTF-8"),
                    expected
                );
                assert_eq!(
                    borrowed.to_str().expect("converted axis is valid UTF-8"),
                    expected
                );
                assert_eq!(
                    owned
                        .extract::<DirectionXYZ>()
                        .expect("emitted DirectionXYZ string extracts"),
                    direction
                );
                assert_eq!(
                    borrowed
                        .extract::<DirectionXYZ>()
                        .expect("emitted DirectionXYZ string extracts"),
                    direction
                );
                assert_eq!(
                    crate::domain::OperatorValue::from(direction),
                    crate::domain::OperatorValue::String(expected.to_owned())
                );
                assert_eq!(
                    crate::domain::OperatorValue::from(AxisEnum::from(direction)),
                    crate::domain::OperatorValue::String(axis_expected.to_owned())
                );
            }
        });
    }

    #[test]
    fn direction_xyz_python_extraction_preserves_diagnostics() {
        ::pyo3::Python::initialize();
        ::pyo3::Python::attach(|py| {
            let invalid = "nonsense"
                .into_pyobject(py)
                .expect("invalid-axis test string is representable in Python");
            let error = invalid.extract::<DirectionXYZ>().unwrap_err();
            assert!(error.is_instance_of::<::pyo3::exceptions::PyValueError>(py));
            assert!(error.to_string().contains("Invalid axis: nonsense"));

            let not_a_string = 42_u8
                .into_pyobject(py)
                .expect("non-string test integer is representable in Python");
            let error = not_a_string.extract::<DirectionXYZ>().unwrap_err();
            assert!(error.is_instance_of::<::pyo3::exceptions::PyTypeError>(py));
        });
    }
}
