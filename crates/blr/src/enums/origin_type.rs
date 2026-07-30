//! Origin-set operation type for `object.origin_set`.
use crate::macros::string_enum;

string_enum! {
    /// Specifies the target location for the `object.origin_set` operator.
    pub enum OriginType {
        /// Move the geometry to the current origin, keeping the origin fixed.
        GeometryOrigin => "GEOMETRY_ORIGIN",
        /// Move the origin to the center of mass (surface).
        OriginCenterOfMass => "ORIGIN_CENTER_OF_MASS",
        /// Move the origin to the center of mass (volume).
        OriginCenterOfVolume => "ORIGIN_CENTER_OF_VOLUME",
        /// Move the origin to the 3D cursor position.
        OriginCursor => "ORIGIN_CURSOR",
        /// Move the origin to the geometric center of the object's data.
        OriginGeometry => "ORIGIN_GEOMETRY",
    }
}
