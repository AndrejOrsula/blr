//! Blender 5.2 geometry-nodes modifier input plumbing.
//!
//! The 4.x `IDProperty` scheme (`modifier["Socket_N"]`) is gone in 5.x; group inputs live at
//! `modifier.properties.inputs.<identifier>.value` on RUNTIME-registered RNA types that the
//! static schema (and therefore `blr_sys`) cannot see. Everything below `properties` is
//! deliberately raw attribute access. Input names are resolved through the assigned geometry
//! interface before identifiers, so inherited property-group attributes cannot shadow a socket.
pub use super::nodes_modifier_ext::{
    NodesModifier_bake_target, NodesModifierBake_bake_mode, NodesModifierBake_bake_target,
    NodesModifierExt,
};
