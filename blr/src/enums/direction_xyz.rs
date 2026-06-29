use crate::{result::Result, BlError};
use std::fmt;

/// Wrapper around option for certain functions (unofficial)
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectionXYZ {
    PosX,
    PosY,
    PosZ,
    NegX,
    NegY,
    NegZ,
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
