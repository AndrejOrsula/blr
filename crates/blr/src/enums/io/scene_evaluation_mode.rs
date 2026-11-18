use crate::macros::string_enum;
string_enum! {
/// Evaluation state used to gather scene objects for export.
pub enum SceneEvaluationMode {
    /// Evaluate objects as they appear in a render.
    Render => "RENDER",
    /// Evaluate objects as they appear in the viewport.
    Viewport => "VIEWPORT",
}
}

crate::enums::impl_string_conversions!(SceneEvaluationMode);
