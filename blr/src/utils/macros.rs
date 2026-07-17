macro_rules! enum_expand_inner_match {
    { match $value:ident for $inner:ident in [$($variant:path,)+] {
        => $target:expr,
        _ => $default:expr$(,)?
    }}=> {
        match $value {
            $($variant($inner) => $target,)+
            _ => $default,
        }
    };
    { match $value:ident for $inner:ident in [$($variant:path,)+] {
        => $target:expr$(,)?
    }}=> {
        match $value {
            $($variant($inner) => $target,)+
        }
    };
}
pub(crate) use enum_expand_inner_match;

macro_rules! enum_wrap_inner_fn {
    { { $(#[$meta:meta])* $vis:vis fn $fn_name:ident$(<$lf_fn:lifetime>)?(&mut self$(, $arg:ident: $arg_type:ty)*) $(-> $($return_value:tt)+)? } for [$($variant:path,)+]} => {
        $(#[$meta])*
        #[allow(missing_docs)]
        $vis fn $fn_name$(<$lf_fn>)?(&mut self$(, $arg: $arg_type)*) $(-> $($return_value)+)? {
            $crate::macros::enum_expand_inner_match! {
                match self for variant in [$($variant,)+] {
                    => variant.$fn_name($($arg),*),
                }
            }
        }
    };
    { { $(#[$meta:meta])* $vis:vis fn $fn_name:ident$(<$lf_fn:lifetime>)?(&self$(, $arg:ident: $arg_type:ty)*) $(-> $($return_value:tt)+)? } for [$($variant:path,)+]} => {
        $(#[$meta])*
        #[allow(missing_docs)]
        $vis fn $fn_name$(<$lf_fn>)?(&self$(, $arg: $arg_type)*) $(-> $($return_value)+)? {
            $crate::macros::enum_expand_inner_match! {
                match self for variant in [$($variant,)+] {
                    => variant.$fn_name($($arg),*),
                }
            }
        }
    };
    { { $(#[$meta:meta])* $vis:vis fn $fn_name:ident$(<$lf_fn:lifetime>)?(self$(, $arg:ident: $arg_type:ty)*) $(-> $($return_value:tt)+)? } for [$($variant:path,)+]} => {
        $(#[$meta])*
        #[allow(missing_docs)]
        $vis fn $fn_name$(<$lf_fn>)?(self$(, $arg: $arg_type)*) $(-> $($return_value)+)? {
            $crate::macros::enum_expand_inner_match! {
                match self for variant in [$($variant,)+] {
                    => variant.$fn_name($($arg),*),
                }
            }
        }
    };
}
pub(crate) use enum_wrap_inner_fn;

/// Defines an operator-argument config struct and, from the *same* field list,
/// an inherent `build_kwargs` that serializes every field into a kwargs dict.
///
/// This makes a dropped operator kwarg impossible: a field cannot exist on the
/// struct without appearing in `build_kwargs`. Struct-level attributes (derives,
/// docs, `#[allow(...)]`) and per-field attributes (docs, `#[builder(...)]`) are
/// preserved verbatim. Each `set_item` uses the field's `IntoPyObject`, so a
/// field's wire encoding is decided by its type (see `AxisEnum`).
macro_rules! operator_config {
    (
        $(#[$sattr:meta])*
        $vis:vis struct $name:ident {
            $(
                $(#[$fattr:meta])*
                $fvis:vis $field:ident : $fty:ty
            ),* $(,)?
        }
    ) => {
        $(#[$sattr])*
        $vis struct $name {
            $(
                $(#[$fattr])*
                $fvis $field: $fty,
            )*
        }

        impl $name {
            /// Serializes every field into a Blender operator kwargs dict.
            #[allow(dead_code)]
            pub(crate) fn build_kwargs<'py>(
                &self,
                py: ::pyo3::Python<'py>,
            ) -> $crate::result::Result<::pyo3::Bound<'py, ::pyo3::types::PyDict>> {
                let dict = ::pyo3::types::PyDict::new(py);
                $(
                    // Fully-qualified trait call keeps the macro self-contained: no
                    // `use PyDictMethods` required at the call site (and no unused-import
                    // warning if a config ever has zero fields).
                    ::pyo3::types::PyDictMethods::set_item(
                        &dict,
                        ::pyo3::intern!(py, ::std::stringify!($field)),
                        self.$field.clone(),
                    )?;
                )*
                ::std::result::Result::Ok(dict)
            }
        }
    };
}
pub(crate) use operator_config;

/// Defines a string-backed operator-argument enum: a plain C-like enum plus the string
/// round-trip glue every hand-authored enum needs — `TryFrom<&str>`, `Display`, `FromPyObject`,
/// and `IntoPyObject` for both the value and its reference. Each variant's serialisation string
/// is given inline (`Variant => "STRING"`), so a variant's wire encoding lives next to it.
///
/// Mirrors [`operator_config!`]'s approach (generate the repetitive glue from one declaration);
/// a generated round-trip test proves every variant survives `to_string()` → `try_from`.
macro_rules! string_enum {
    (
        $(#[$emeta:meta])*
        $vis:vis enum $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident => $repr:literal ),+ $(,)?
        }
    ) => {
        $(#[$emeta])*
        #[repr(u8)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis enum $name {
            $( $(#[$vmeta])* $variant, )+
        }

        impl ::core::convert::TryFrom<&str> for $name {
            type Error = $crate::BlError;
            fn try_from(s: &str) -> $crate::result::Result<Self> {
                ::core::result::Result::Ok(match s {
                    $( $repr => Self::$variant, )+
                    _ => {
                        return ::core::result::Result::Err($crate::BlError::ValueError(
                            ::std::format!(concat!("Unknown ", stringify!($name), ": {}"), s),
                        ))
                    }
                })
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(match self {
                    $( Self::$variant => $repr, )+
                })
            }
        }

        impl<'py> ::pyo3::FromPyObject<'_, 'py> for $name {
            type Error = ::pyo3::PyErr;
            fn extract(
                obj: ::pyo3::Borrowed<'_, 'py, ::pyo3::types::PyAny>,
            ) -> ::pyo3::PyResult<Self> {
                let s: ::std::string::String =
                    ::pyo3::types::PyAnyMethods::extract(&obj.to_owned())?;
                Self::try_from(s.as_str()).map_err(::std::convert::Into::into)
            }
        }

        impl<'py> ::pyo3::IntoPyObject<'py> for $name {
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

        impl<'py> ::pyo3::IntoPyObject<'py> for &$name {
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
            use super::$name;

            #[test]
            fn string_roundtrip() {
                for (variant, repr) in [$( ($name::$variant, $repr), )+] {
                    assert_eq!(variant.to_string(), repr);
                    assert_eq!(
                        <$name as ::core::convert::TryFrom<&str>>::try_from(repr).unwrap(),
                        variant
                    );
                }
                assert!(matches!(
                    <$name as ::core::convert::TryFrom<&str>>::try_from("nonsense"),
                    ::core::result::Result::Err($crate::BlError::ValueError(_))
                ));
            }
        }
    };
}
pub(crate) use string_enum;

#[cfg(test)]
mod operator_config_tests {
    #![allow(dead_code)]
    // `operator_config!` is textually in scope here (this module is declared after
    // the macro definition in the same file), so no `use super::operator_config;`.

    operator_config! {
        #[derive(Debug, Clone)]
        struct DemoConfig {
            /// a flag
            pub flag: bool,
            /// a count
            pub count: i32,
        }
    }

    // Compile-time proof the struct, its fields, and `build_kwargs` all exist;
    // never executed. Referencing the fn item (without calling) is enough: the
    // method cannot exist unless the macro expanded correctly, and it is not
    // invoked because constructing kwargs needs a Python interpreter, which is
    // unavailable in CI.
    fn _proves(c: &DemoConfig) {
        let _ = (&c.flag, &c.count);
        let _ = DemoConfig::build_kwargs;
    }
}
