//! Alignment option for Blender operator arguments.
use crate::{result::Result, BlError};
use std::fmt;

/// Alignment of a newly-created or transformed object relative to a reference frame.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alignment {
    /// Align to the 3D cursor.
    Cursor,
    /// Align to the current viewport view.
    View,
    /// Align to the world (global) axes.
    World,
}

impl TryFrom<&str> for Alignment {
    type Error = BlError;

    fn try_from(s: &str) -> Result<Self> {
        Ok(match s {
            "CURSOR" => Self::Cursor,
            "VIEW" => Self::View,
            "WORLD" => Self::World,
            _ => Err(BlError::ValueError(format!("Unknown alignment: {s}")))?,
        })
    }
}

impl fmt::Display for Alignment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cursor => write!(f, "CURSOR"),
            Self::View => write!(f, "VIEW"),
            Self::World => write!(f, "WORLD"),
        }
    }
}

impl<'py> ::pyo3::FromPyObject<'_, 'py> for Alignment {
    type Error = ::pyo3::PyErr;
    fn extract(obj: ::pyo3::Borrowed<'_, 'py, ::pyo3::types::PyAny>) -> ::pyo3::PyResult<Self> {
        let s: ::std::string::String = ::pyo3::types::PyAnyMethods::extract(&obj.to_owned())?;
        Self::try_from(s.as_str()).map_err(::std::convert::Into::into)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for Alignment {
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

impl<'py> ::pyo3::IntoPyObject<'py> for &Alignment {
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
    fn alignment_string_roundtrip() {
        for v in [Alignment::Cursor, Alignment::View, Alignment::World] {
            assert_eq!(Alignment::try_from(v.to_string().as_str()).unwrap(), v);
        }
        assert!(matches!(
            Alignment::try_from("nonsense"),
            Err(crate::BlError::ValueError(_))
        ));
    }
}
