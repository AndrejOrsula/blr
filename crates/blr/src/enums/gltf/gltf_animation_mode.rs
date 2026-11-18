use crate::macros::string_enum;

string_enum! {
    /// Source selection used for glTF animation export.
    pub enum GltfAnimationMode {
        /// Export actions.
        Actions => "ACTIONS",
        /// Export only active actions.
        ActiveActions => "ACTIVE_ACTIONS",
        /// Broadcast actions across matching objects.
        Broadcast => "BROADCAST",
        /// Export NLA tracks.
        NlaTracks => "NLA_TRACKS",
        /// Export scene animation.
        Scene => "SCENE",
    }
}

crate::enums::impl_string_conversions!(GltfAnimationMode);
