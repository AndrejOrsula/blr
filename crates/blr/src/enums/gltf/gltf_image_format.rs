use crate::macros::string_enum;

string_enum! {
    /// Texture image encoding selected by the glTF exporter.
    pub enum GltfImageFormat {
        /// Choose an image format automatically.
        Auto => "AUTO",
        /// Encode images as JPEG.
        Jpeg => "JPEG",
        /// Encode images as WebP.
        Webp => "WEBP",
        /// Do not export texture images.
        None => "NONE",
    }
}

crate::enums::impl_string_conversions!(GltfImageFormat);
