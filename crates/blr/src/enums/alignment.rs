//! Alignment option for Blender operator arguments.
use crate::macros::string_enum;

string_enum! {
    /// Alignment of a newly-created or transformed object relative to a reference frame.
    pub enum Alignment {
        /// Align to the 3D cursor.
        Cursor => "CURSOR",
        /// Align to the current viewport view.
        View => "VIEW",
        /// Align to the world (global) axes.
        World => "WORLD",
    }
}
