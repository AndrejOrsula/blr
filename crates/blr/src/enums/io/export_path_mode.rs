use crate::macros::string_enum;
string_enum! {
/// How file paths are written into exported files.
pub enum ExportPathMode {
    /// Write relative paths, including subdirectories, when possible.
    Auto => "AUTO",
    /// Write absolute paths.
    Absolute => "ABSOLUTE",
    /// Write paths relative to the export file.
    Relative => "RELATIVE",
    /// Match the absolute or relative style of the input path.
    Match => "MATCH",
    /// Write only the file name.
    Strip => "STRIP",
    /// Copy the resource to the destination path or subdirectory.
    Copy => "COPY",
}
}

crate::enums::impl_string_conversions!(ExportPathMode);
