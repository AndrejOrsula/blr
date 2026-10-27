//! Shared vocabulary and collection plumbing for Blender 5.2 bundle/closure/simulation/repeat
//! node items.
//!
//! Every bundle/closure/simulation/repeat node stores its dynamic sockets as an item collection
//! with the same grammar (`new(socket_type, name)` / `remove` / `clear` / `move`), but the
//! generated layer exposes eleven structurally identical `*_socket_type` enums (24 variants each)
//! and nine `*_structure_type` enums (6 variants each) — one per item/node family; simulation
//! state items carry an `attribute_domain` instead of a `structure_type`, and repeat items carry
//! neither. [`SocketItemType`]
//! and [`StructureType`] are the single hand-layer vocabulary; bidirectional [`From`] conversions
//! with every generated counterpart let callers drive the generated getters/setters through the
//! shared enums (e.g. `item.set_structure_type(access, &StructureType::Field.into())?`).
//!
//! Mutation helpers call the collection attribute duck-typed (`getattr` + `call_method`): on
//! Blender 5.2, RNA collections can fail `isinstance` against their own generated class, so
//! bridging through the generated `*Items::from_py_any` would error at runtime.
//! Every dispatched item creation, removal, clear, move, or property write fences all outstanding
//! evaluated-mesh reservations; preflight validation runs before that boundary and therefore
//! preserves unrelated reservations.
//! Property writes snapshot the old value and verify the requested value after dispatch. A setter
//! error is ordinary only when the old value is still readable; changed or unreadable state is a
//! [`crate::BlError::PartialMutation`] with an exact-restore attempt, and restore diagnostics are kept
//! alongside the primary error.
//!
//! # Validity
//!
//! Safe item APIs return [`NodeItemKey`] rather than generated item wrappers. A key retains the
//! owning node-tree handle, a stable logical collection identity (document epoch, tree
//! `session_uid`, node RNA address, and attribute), an RNA type witness, a generation, and an
//! index. Every safe collection mutation advances the collection generation before calling
//! Python; every key operation checks epoch and generation in Rust, then re-acquires the node by
//! pointer plus witness from the owning tree's `nodes` collection before fetching the item. A
//! stale key therefore returns an error before Blender can dereference an invalid item pointer.
//! Item creation registers cleanup against the exact returned handle before fallible identity
//! and collection readback, then proves that the item's stable name/type identity is the sole
//! collection addition. Blender reallocates dynamic item storage on collection mutation, so RNA
//! pointers are only used for the immediate returned handle and never for the collection delta;
//! collateral additions or removals are reported as uncertain mutation.
//! Different collections have independent generations.
//!
//! Removing a node through [`NodeTreeExt::remove_node`](super::NodeTreeExt::remove_node), or the
//! rollback of a failed node creation, retires every collection generation issued for it before
//! Blender frees the node, even when the removal then fails. Blender 5.2 reuses a freed node's address for the next node of the same type in the
//! same tree, and nodes carry no `session_uid`, so a retained [`NodeItemCollection`] or
//! [`NodeItemKey`] of the removed node would otherwise re-acquire the replacement by pointer and
//! witness. Retired collections and keys fail in Rust before Python access; a collection fetched
//! from the replacement node starts a fresh generation. Nodes removed outside the safe facade
//! (raw Python, operators or undo) are not retired.
//!
//! Generated item wrappers remain available through the explicit [`blr_sys`] raw
//! tier only. The hand-layer exports intentionally do not re-export their generated methods.

mod collection;
mod identity;
mod item_types;
mod key;
/// Measurement seam for `BLR-PERF-06`.
///
/// Compiled only under `--cfg blr_perf_probe`, so ordinary builds, the published package, and
/// every repository gate are byte-identical without it. The probe reaches the real generation map
/// and the real mutex; it never touches Python, so its cells can run on any thread.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf_probe;
/// The Python/session ordering oracle is separate from the Python-free map measurement seam.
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
pub(crate) use identity::clear_document_cache;
#[cfg(test)]
pub(crate) use identity::document_cache_probe_for_test;
pub(crate) use key::{items_clear, items_move, items_new, items_remove, items_remove_at};
