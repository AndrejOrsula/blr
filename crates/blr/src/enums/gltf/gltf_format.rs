use crate::macros::string_enum;

string_enum! {
    /// Output container selected by the glTF exporter.
    pub enum GltfFormat {
        /// Export one binary glTF file (`.glb`).
        Glb => "GLB",
        /// Export JSON glTF with separate resources (`.gltf`).
        Separate => "GLTF_SEPARATE",
    }
}

crate::enums::impl_string_conversions!(GltfFormat);
