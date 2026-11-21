//! Crate-internal declaration macros: enum token tables, operator configuration structs and
//! their builders.

macro_rules! enum_expand_inner_match {
    { match $value:ident for $inner:ident in [$($variant:path,)+] {
        => $target:expr_2021,
        _ => $default:expr_2021$(,)?
    }}=> {
        match $value {
            $($variant($inner) => $target,)+
            _ => $default,
        }
    };
    { match $value:ident for $inner:ident in [$($variant:path,)+] {
        => $target:expr_2021$(,)?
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

/// Defines a `derive_builder` struct and its documented builder round trip from one declaration:
/// `T::builder()`, `T::configure(self)` and `From<T> for TBuilder`.
///
/// The leading `#[into_builder(TBuilder)]` marker names the builder that `#[derive(Builder)]`
/// generates; `macro_rules!` cannot derive that identifier itself. The marker is consumed, and
/// every other struct and field attribute is preserved verbatim. The conversion destructures and
/// rebuilds every field, so it cannot drift from the struct.
macro_rules! into_builder {
    (
        #[into_builder($builder:ident)]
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

        impl ::core::convert::From<$name> for $builder {
            fn from($name { $($field),* }: $name) -> Self {
                Self {
                    $( $field: ::core::option::Option::Some($field), )*
                }
            }
        }

        impl $name {
            /// Returns a builder with no field set.
            #[must_use]
            pub fn builder() -> $builder {
                <$builder as ::core::default::Default>::default()
            }

            /// Returns a builder with every field set from `self`, for changing selected fields.
            #[must_use]
            pub fn configure(self) -> $builder {
                self.into()
            }
        }
    };
}
pub(crate) use into_builder;

/// Defines an operator-argument config struct and, from the *same* field list,
/// an inherent `build_arguments` that records every field as a wire-neutral value.
///
/// This makes a dropped operator kwarg impossible: a field cannot exist on the
/// struct without appearing in `build_arguments`. Struct-level attributes (derives,
/// docs, lint attributes) and per-field attributes (docs, `#[builder(...)]`) are
/// preserved verbatim. A leading `#[into_builder(TBuilder)]` marker also defines the
/// struct through [`into_builder!`]. The runtime adapter owns the only conversion from
/// these domain values to a Python kwargs dictionary.
macro_rules! operator_config {
    (@arguments $name:ident { $($field:ident),* }) => {
        impl $name {
            /// Records every field as wire-neutral Blender operator arguments.
            #[must_use]
            pub(crate) fn build_arguments(&self) -> $crate::domain::OperatorArguments {
                #[allow(unused_mut)] // Empty operator configs still share this expansion.
                let mut arguments = $crate::domain::OperatorArguments::new();
                $(
                    let _ = arguments.insert(
                        ::std::stringify!($field),
                        self.$field.clone(),
                    );
                )*
                arguments
            }
        }
    };
    (
        #[into_builder($builder:ident)]
        $(#[$sattr:meta])*
        $vis:vis struct $name:ident {
            $(
                $(#[$fattr:meta])*
                $fvis:vis $field:ident : $fty:ty
            ),* $(,)?
        }
    ) => {
        $crate::macros::into_builder! {
            #[into_builder($builder)]
            $(#[$sattr])*
            $vis struct $name {
                $(
                    $(#[$fattr])*
                    $fvis $field: $fty,
                )*
            }
        }

        $crate::macros::operator_config!(@arguments $name { $($field),* });
    };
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

        $crate::macros::operator_config!(@arguments $name { $($field),* });
    };
}
pub(crate) use operator_config;

/// Defines a string-backed operator-argument enum: a plain C-like enum plus the string
/// round-trip glue every hand-authored enum needs — `TryFrom<&str>`, `FromStr`, `Display`,
/// `FromPyObject`, and `IntoPyObject` for both the value and its reference. Each variant's
/// serialisation string is given inline (`Variant => "STRING"`), so a variant's wire encoding
/// lives next to it.
///
/// Mirrors [`operator_config!`]'s approach (generate the repetitive glue from one declaration);
/// a generated round-trip test proves every variant survives `to_string()` → `parse`.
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

        impl ::core::str::FromStr for $name {
            type Err = $crate::BlError;
            fn from_str(s: &str) -> ::core::result::Result<Self, Self::Err> {
                Self::try_from(s)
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
                <&$name as ::pyo3::IntoPyObject<'py>>::into_pyobject(&self, py)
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
                ::core::result::Result::Ok(::pyo3::types::PyString::new(
                    py,
                    match self {
                        $( $name::$variant => $repr, )+
                    },
                ))
            }
        }

        #[cfg(test)]
        mod tests {
            use ::pyo3::IntoPyObject as _;
            use ::pyo3::types::{PyAnyMethods as _, PyStringMethods as _};

            use super::$name;

            #[test]
            fn string_roundtrip() {
                for (variant, repr) in [$( ($name::$variant, $repr), )+] {
                    assert_eq!(variant.to_string(), repr);
                    assert_eq!(
                        <$name as ::core::convert::TryFrom<&str>>::try_from(repr).expect("serialized enum variant should parse"),
                        variant
                    );
                    assert_eq!(repr.parse::<$name>().expect("serialized enum variant should parse"), variant);
                }
                let try_from_error =
                    <$name as ::core::convert::TryFrom<&str>>::try_from("nonsense").expect_err("unknown enum variant should be rejected");
                let from_str_error = "nonsense".parse::<$name>().expect_err("unknown enum variant should be rejected");
                assert_eq!(from_str_error.to_string(), try_from_error.to_string());
                assert!(matches!(
                    from_str_error,
                    $crate::BlError::ValueError(_)
                ), "unknown enum string should produce a value error");

                ::pyo3::Python::initialize();
                ::pyo3::Python::attach(|py| {
                    for (variant, repr) in [$( ($name::$variant, $repr), )+] {
                        let owned = ::pyo3::IntoPyObject::into_pyobject(variant, py).expect("enum should convert to a Python string");
                        assert!(
                            owned.is_instance_of::<::pyo3::types::PyString>(),
                            "enum value should convert to a Python string"
                        );
                        assert_eq!(owned.to_str().expect("enum string should be valid UTF-8"), repr);
                        assert_eq!(owned.extract::<$name>().expect("enum string should extract"), variant);

                        let borrowed = ::pyo3::IntoPyObject::into_pyobject(&variant, py).expect("enum reference should convert to a Python string");
                        assert!(
                            borrowed.is_instance_of::<::pyo3::types::PyString>(),
                            "enum reference should convert to a Python string"
                        );
                        assert_eq!(borrowed.to_str().expect("enum string should be valid UTF-8"), repr);
                        assert_eq!(borrowed.extract::<$name>().expect("enum string should extract"), variant);
                    }

                    let non_string = 7u8.into_pyobject(py).expect("integer should convert to a Python integer");
                    let type_error = non_string.extract::<$name>().expect_err("non-string Python value should be rejected");
                    assert!(
                        type_error.is_instance_of::<::pyo3::exceptions::PyTypeError>(py),
                        "non-string Python value should produce a type error"
                    );

                    let unknown = ::pyo3::types::PyString::new(py, "nonsense");
                    let value_error = unknown.extract::<$name>().expect_err("unknown enum string should be rejected");
                    assert!(
                        value_error.is_instance_of::<::pyo3::exceptions::PyValueError>(py),
                        "unknown enum string should produce a value error"
                    );
                });
            }
        }
    };
}
pub(crate) use string_enum;

#[cfg(test)]
mod operator_config_tests {
    // `operator_config!` is textually in scope here (this module is declared after
    // the macro definition in the same file), so no `use super::operator_config;`.
    use crate::domain::OperatorValue;

    operator_config! {
        #[derive(Debug, Clone)]
        struct DemoConfig {
            /// A flag.
            pub flag: bool,
            /// A count.
            pub count: i32,
        }
    }

    #[test]
    fn build_arguments_records_every_field() {
        let arguments = DemoConfig {
            flag: true,
            count: -3,
        }
        .build_arguments();
        assert_eq!(arguments.len(), 2);
        assert_eq!(arguments.get("flag"), Some(&OperatorValue::Bool(true)));
        assert_eq!(arguments.get("count"), Some(&OperatorValue::Signed(-3)));
    }
}

#[cfg(test)]
mod into_builder_tests {
    use derive_builder::Builder;

    into_builder! {
        #[into_builder(DemoBuilder)]
        #[derive(Debug, Clone, Default, PartialEq, Builder)]
        #[builder(default)]
        struct Demo {
            flag: bool,
            count: i32,
        }
    }

    #[test]
    fn configure_round_trips_every_field_and_builder_starts_unset() {
        let value = Demo {
            flag: true,
            count: -3,
        };
        assert_eq!(
            value
                .clone()
                .configure()
                .build()
                .expect("configured Demo should build"),
            value
        );
        assert_eq!(
            Demo::builder()
                .count(5)
                .build()
                .expect("Demo builder should build"),
            Demo {
                flag: false,
                count: 5
            }
        );
        assert_eq!(
            DemoBuilder::from(value.clone())
                .build()
                .expect("converted Demo builder should build"),
            value
        );
    }
}
