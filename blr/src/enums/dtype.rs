//! Blender node-socket data type enum.
use crate::{result::Result, BlError};
use std::fmt;

/// Blender node-socket data type used in geometry-node and shader-node operations.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dtype {
    /// Boolean socket type.
    Boolean,
    /// Collection socket type.
    Collection,
    /// Custom (plugin-defined) socket type.
    Custom,
    /// Geometry socket type.
    Geometry,
    /// Image socket type.
    Image,
    /// Integer socket type.
    Int,
    /// Material socket type.
    Material,
    /// Object socket type.
    Object,
    /// RGBA color socket type.
    Rgba,
    /// Shader socket type.
    Shader,
    /// String socket type.
    String,
    /// Texture socket type.
    Texture,
    /// Float value socket type.
    Value,
    /// 3D vector socket type.
    Vector,
}

impl TryFrom<&str> for Dtype {
    type Error = BlError;

    fn try_from(s: &str) -> Result<Self> {
        Ok(match s {
            "BOOLEAN" => Self::Boolean,
            "COLLECTION" => Self::Collection,
            "CUSTOM" => Self::Custom,
            "GEOMETRY" => Self::Geometry,
            "IMAGE" => Self::Image,
            "INT" => Self::Int,
            "MATERIAL" => Self::Material,
            "OBJECT" => Self::Object,
            "RGBA" => Self::Rgba,
            "SHADER" => Self::Shader,
            "STRING" => Self::String,
            "TEXTURE" => Self::Texture,
            "VALUE" => Self::Value,
            "VECTOR" => Self::Vector,
            _ => Err(BlError::ValueError(format!("Invalid data type: {s}")))?,
        })
    }
}

impl fmt::Display for Dtype {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Boolean => write!(f, "BOOLEAN"),
            Self::Collection => write!(f, "COLLECTION"),
            Self::Custom => write!(f, "CUSTOM"),
            Self::Geometry => write!(f, "GEOMETRY"),
            Self::Image => write!(f, "IMAGE"),
            Self::Int => write!(f, "INT"),
            Self::Material => write!(f, "MATERIAL"),
            Self::Object => write!(f, "OBJECT"),
            Self::Rgba => write!(f, "RGBA"),
            Self::Shader => write!(f, "SHADER"),
            Self::String => write!(f, "STRING"),
            Self::Texture => write!(f, "TEXTURE"),
            Self::Value => write!(f, "VALUE"),
            Self::Vector => write!(f, "VECTOR"),
        }
    }
}

impl<'py> ::pyo3::FromPyObject<'_, 'py> for Dtype {
    type Error = ::pyo3::PyErr;
    fn extract(obj: ::pyo3::Borrowed<'_, 'py, ::pyo3::types::PyAny>) -> ::pyo3::PyResult<Self> {
        let s: ::std::string::String = ::pyo3::types::PyAnyMethods::extract(&obj.to_owned())?;
        Self::try_from(s.as_str()).map_err(::std::convert::Into::into)
    }
}

impl<'py> ::pyo3::IntoPyObject<'py> for Dtype {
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

impl<'py> ::pyo3::IntoPyObject<'py> for &Dtype {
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
    fn dtype_string_roundtrip() {
        for v in [
            Dtype::Boolean,
            Dtype::Collection,
            Dtype::Custom,
            Dtype::Geometry,
            Dtype::Image,
            Dtype::Int,
            Dtype::Material,
            Dtype::Object,
            Dtype::Rgba,
            Dtype::Shader,
            Dtype::String,
            Dtype::Texture,
            Dtype::Value,
            Dtype::Vector,
        ] {
            assert_eq!(Dtype::try_from(v.to_string().as_str()).unwrap(), v);
        }
        assert!(matches!(
            Dtype::try_from("nonsense"),
            Err(crate::BlError::ValueError(_))
        ));
    }
}
