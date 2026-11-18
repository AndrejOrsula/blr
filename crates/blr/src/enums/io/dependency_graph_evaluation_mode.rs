use crate::macros::string_enum;
string_enum! {
/// Object evaluation source used by the OBJ and STL exporters.
pub enum DependencyGraphEvaluationMode {
    /// Export objects evaluated for rendering.
    Render => "DAG_EVAL_RENDER",
    /// Export objects evaluated for the viewport.
    Viewport => "DAG_EVAL_VIEWPORT",
}
}

crate::enums::impl_string_conversions!(DependencyGraphEvaluationMode);
