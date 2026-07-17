//! Center-point reference for the `object.origin_set` operator.
use crate::macros::string_enum;

string_enum! {
    /// Reference point used to compute the new origin when calling `object.origin_set`.
    pub enum OriginCenter {
        /// Use the center of the object's bounding box.
        Bounds => "BOUNDS",
        /// Use the median position of the object's geometry elements.
        Median => "MEDIAN",
    }
}
