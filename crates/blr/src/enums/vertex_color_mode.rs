use crate::domain::OperatorValue;
use crate::macros::string_enum;

string_enum! {
    /// Color-space interpretation for imported or exported vertex-color values.
    pub enum VertexColorMode {
        /// Do not read or write vertex-color data.
        None => "NONE",
        /// Interpret or encode vertex-color values using the sRGB color space.
        Srgb => "SRGB",
        /// Interpret or encode vertex-color values in linear color space.
        Linear => "LINEAR",
    }
}

impl From<VertexColorMode> for OperatorValue {
    fn from(value: VertexColorMode) -> Self {
        Self::String(value.to_string())
    }
}

impl From<VertexColorMode> for String {
    fn from(value: VertexColorMode) -> Self {
        value.to_string()
    }
}

impl From<&VertexColorMode> for String {
    fn from(value: &VertexColorMode) -> Self {
        value.to_string()
    }
}

#[cfg(test)]
mod conversion_tests {
    use super::VertexColorMode;
    use crate::domain::OperatorValue;

    #[test]
    fn vertex_color_mode_converts_to_canonical_tokens() {
        for (mode, token) in [
            (VertexColorMode::None, "NONE"),
            (VertexColorMode::Srgb, "SRGB"),
            (VertexColorMode::Linear, "LINEAR"),
        ] {
            assert_eq!(String::from(mode), token);
            assert_eq!(String::from(&mode), token);
            assert_eq!(
                OperatorValue::from(mode),
                OperatorValue::String(token.to_owned())
            );
            assert_eq!(
                token
                    .parse::<VertexColorMode>()
                    .expect("canonical token parses as VertexColorMode"),
                mode
            );
        }
    }
}
