//! Shared vocabulary and safe collection access for Blender 5.2 bundle, closure, simulation, and
//! repeat-node items.
//!
//! These nodes expose dynamic item collections with `new`, `remove`, `clear`, and `move` methods.
//! [`SocketItemType`] and [`StructureType`] replace the generated family-specific enums; `From`
//! conversions preserve access to generated getters and setters. Simulation items use an attribute
//! domain instead of a structure type, and repeat items use neither.
//!
//! Collection access is duck-typed because Blender 5.2 RNA collections may fail `isinstance`
//! checks against their generated classes. Dispatched mutations invalidate evaluated-mesh
//! reservations; preflight failures do not. Property writes verify the result and attempt exact
//! restoration. A setter error is ordinary only if the old value remains readable; changed or
//! unreadable state returns [`crate::BlError::PartialMutation`] with restoration errors retained.
//!
//! # Validity
//!
//! Safe APIs return [`NodeItemKey`] instead of generated wrappers. Keys retain the owning tree,
//! node and collection identity, document epoch, generation, and item index. Each operation checks
//! epoch and generation, then reacquires the node from its tree before accessing the item, so stale
//! keys fail before Blender can dereference an invalid item pointer. Mutations advance only that
//! collection's generation. Creation cleanup is registered against the returned handle before
//! readback; the item must be the sole addition by stable name and type. Blender reallocates item
//! storage during mutations, so pointers are not used to prove collection changes. Collateral
//! changes are reported as uncertain mutation.
//!
//! Removing a node through [`NodeTreeExt::remove_node`](super::NodeTreeExt::remove_node), including
//! rollback after failed creation, retires its keys before Blender frees it. This prevents pointer
//! reuse from making a key access a replacement node. A collection fetched from that replacement
//! starts a new generation. Removal through raw Python, operators, or undo does not retire keys.
//!
//! Generated item wrappers remain available through the explicit [`blr_sys`] raw
//! tier only. The hand-layer exports intentionally do not re-export their generated methods.

mod collection;
mod identity;
mod item_types;
mod key;
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf_probe;
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod runtime_probe;
#[cfg(test)]
mod tests;

pub use collection::NodeItemCollection;
pub(crate) use identity::{ItemKind, invalidate_node_generations, node_identity_for_tree};
pub use item_types::{SocketItemType, StructureType};
pub use key::NodeItemKey;

pub(crate) use collection::items_collection;
#[cfg(test)]
pub(crate) use identity::document_cache_probe_for_test;
pub(crate) use key::{items_clear, items_move, items_new, items_remove, items_remove_at};
