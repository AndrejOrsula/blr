//! Operations for the generated [`crate::types::Object`] newtype.
//!
//! `blr_sys` provides the object subtypes and generic downcasts through
//! `PyObjectBase::downcast::<T>()`. This module adds object workflows using `blr_sys` and
//! [`crate::math`], with numeric inputs standardized on `f64`. Since operators are absent from the
//! generated API, these calls use `bpy::ops_call` with keyword dictionaries.
mod animation;
mod armature_ops;
mod context;
/// `BLR-PERF-04` measurement helper; compiled only under `--cfg blr_perf_probe`.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod context_perf_probe {
    pub use super::context::isolate_and_restore;
}
mod data;
mod lifecycle;
mod modifiers;
mod object_ext;
mod snapshot;
mod transform;

use context::ObjectToken;

pub use object_ext::{
    DataLayers, KeyframeTransformOutcome, MeshSnapshotSource, ModeAwareKeyframeTransformOutcome,
    ObjectExt, ParentTransform, ShapeKeySource,
};

use crate::result;
use crate::types::objects::mesh_geometry;
use crate::utils::python_helpers;
#[cfg(test)]
pub(crate) use context::document_cache_probe_for_test;

/// Clears all document-owned object caches during a document transition.
///
/// Safe collection membership changes use [`clear_mode_contexts_only`] or the identity-based
/// invalidation helper below for mode state; evaluated-mesh invalidation is a separate graph-wide
/// operation after a mutation dispatch.
pub(crate) fn clear_mode_contexts() -> result::Result<()> {
    let mode = context::clear_mode_contexts();
    let mesh = mesh_geometry::clear_document_cache();
    python_helpers::finish_with_cleanup(mode, mesh)
}

/// Clears only receiver-mode snapshots, preserving evaluated-mesh reservations.
pub(crate) fn clear_mode_contexts_only() -> result::Result<()> {
    context::clear_mode_contexts()
}

/// Invalidates mode snapshots by an identity captured before an object mutation dispatch. This
/// avoids touching a Python wrapper again when Blender has already removed or invalidated it.
pub(crate) fn invalidate_mode_context_identity(
    document_epoch: u64,
    session_uid: i64,
) -> result::Result<()> {
    context::clear_mode_context_for_object(ObjectToken {
        document_epoch,
        session_uid,
    })
}

#[cfg(test)]
mod tests;
