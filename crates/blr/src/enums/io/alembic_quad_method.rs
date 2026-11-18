use crate::macros::string_enum;
string_enum! {
/// Polygon triangulation policy for Alembic export.
pub enum AlembicQuadMethod {
    /// Choose a visually pleasing triangulation.
    Beauty => "BEAUTY",
    /// Use the fixed triangulation pattern.
    Fixed => "FIXED",
    /// Use the alternate fixed triangulation pattern.
    FixedAlternate => "FIXED_ALTERNATE",
    /// Split each quad along its shorter diagonal.
    ShortestDiagonal => "SHORTEST_DIAGONAL",
    /// Split each quad along its longer diagonal.
    LongestDiagonal => "LONGEST_DIAGONAL",
}
}

crate::enums::impl_string_conversions!(AlembicQuadMethod);
