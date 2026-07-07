//! Origin-set operation type for `object.origin_set`.
use crate::{result::Result, BlError};
use std::fmt;

/// Specifies the target location for the `object.origin_set` operator.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginType {
    /// Move the geometry to the current origin, keeping the origin fixed.
    GeometryOrigin,
    /// Move the origin to the center of mass (surface).
    OriginCenterOfMass,
    /// Move the origin to the center of mass (volume).
    OriginCenterOfVolume,
    /// Move the origin to the 3D cursor position.
    OriginCursor,
    /// Move the origin to the geometric center of the object's data.
    OriginGeometry,
}

impl TryFrom<&str> for OriginType {
    type Error = BlError;

    fn try_from(s: &str) -> Result<Self> {
        Ok(match s {
            "GEOMETRY_ORIGIN" => Self::GeometryOrigin,
            "ORIGIN_CENTER_OF_MASS" => Self::OriginCenterOfMass,
            "ORIGIN_CENTER_OF_VOLUME" => Self::OriginCenterOfVolume,
            "ORIGIN_CURSOR" => Self::OriginCursor,
            "ORIGIN_GEOMETRY" => Self::OriginGeometry,
            _ => Err(BlError::ValueError(format!("Unknown origin type: {s}")))?,
        })
    }
}

impl fmt::Display for OriginType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GeometryOrigin => write!(f, "GEOMETRY_ORIGIN"),
            Self::OriginCenterOfMass => write!(f, "ORIGIN_CENTER_OF_MASS"),
            Self::OriginCenterOfVolume => write!(f, "ORIGIN_CENTER_OF_VOLUME"),
            Self::OriginCursor => write!(f, "ORIGIN_CURSOR"),
            Self::OriginGeometry => write!(f, "ORIGIN_GEOMETRY"),
        }
    }
}

impl<'py> ::pyo3::FromPyObject<'_, 'py> for OriginType {
    type Error = ::pyo3::PyErr;
    fn extract(obj: ::pyo3::Borrowed<'_, 'py, ::pyo3::types::PyAny>) -> ::pyo3::PyResult<Self> {
        let s: ::std::string::String = ::pyo3::types::PyAnyMethods::extract(&obj.to_owned())?;
        Self::try_from(s.as_str()).map_err(::std::convert::Into::into)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for OriginType {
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

impl<'py> ::pyo3::IntoPyObject<'py> for &OriginType {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_type_string_roundtrip() {
        for v in [
            OriginType::GeometryOrigin,
            OriginType::OriginCenterOfMass,
            OriginType::OriginCenterOfVolume,
            OriginType::OriginCursor,
            OriginType::OriginGeometry,
        ] {
            assert_eq!(OriginType::try_from(v.to_string().as_str()).unwrap(), v);
        }
        assert!(matches!(
            OriginType::try_from("nonsense"),
            Err(crate::BlError::ValueError(_))
        ));
    }
}
