use crate::macros::string_enum;

string_enum! {
    /// How the glTF exporter handles materials.
    pub enum GltfMaterialMode {
        /// Export materials and their supported properties.
        Export => "EXPORT",
        /// Export placeholder materials.
        Placeholder => "PLACEHOLDER",
        /// Export viewport material settings.
        Viewport => "VIEWPORT",
        /// Do not export materials.
        None => "NONE",
    }
}

crate::enums::impl_string_conversions!(GltfMaterialMode);
