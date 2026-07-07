//! Center-point reference for the `object.origin_set` operator.
use crate::{result::Result, BlError};
use std::fmt;

/// Reference point used to compute the new origin when calling `object.origin_set`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginCenter {
    /// Use the center of the object's bounding box.
    Bounds,
    /// Use the median position of the object's geometry elements.
    Median,
}

impl TryFrom<&str> for OriginCenter {
    type Error = BlError;

    fn try_from(s: &str) -> Result<Self> {
        Ok(match s {
            "BOUNDS" => Self::Bounds,
            "MEDIAN" => Self::Median,
            _ => Err(BlError::ValueError(format!("Unknown origin center: {s}")))?,
        })
    }
}

impl fmt::Display for OriginCenter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bounds => write!(f, "BOUNDS"),
            Self::Median => write!(f, "MEDIAN"),
        }
    }
}

impl<'py> ::pyo3::FromPyObject<'_, 'py> for OriginCenter {
    type Error = ::pyo3::PyErr;
    fn extract(obj: ::pyo3::Borrowed<'_, 'py, ::pyo3::types::PyAny>) -> ::pyo3::PyResult<Self> {
        let s: ::std::string::String = ::pyo3::types::PyAnyMethods::extract(&obj.to_owned())?;
        Self::try_from(s.as_str()).map_err(::std::convert::Into::into)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for OriginCenter {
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

impl<'py> ::pyo3::IntoPyObject<'py> for &OriginCenter {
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
    fn origin_center_string_roundtrip() {
        for v in [OriginCenter::Bounds, OriginCenter::Median] {
            assert_eq!(OriginCenter::try_from(v.to_string().as_str()).unwrap(), v);
        }
        assert!(matches!(
            OriginCenter::try_from("nonsense"),
            Err(crate::BlError::ValueError(_))
        ));
    }
}
