use crate::{result::Result, BlError};
use std::fmt;

/// Wrapper around option for certain functions (unofficial)
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginType {
    GeometryOrigin,
    OriginCenterOfMass,
    OriginCenterOfVolume,
    OriginCursor,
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
