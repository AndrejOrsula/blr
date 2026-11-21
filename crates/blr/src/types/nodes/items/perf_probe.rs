//! Python-free generation map measurement seam for `BLR-PERF-06`.
//!
//! Compiled only under `--cfg blr_perf_probe`, so ordinary builds, the published package, and
//! every repository gate are byte-identical without it. The probe reaches the real generation map
//! and the real mutex; it never touches Python, so its cells can run on any thread.

use super::identity;
use super::identity::{
    COLLECTION_GENERATIONS, CollectionAttribute, CollectionGeneration, CollectionIdentity,
    NodeIdentity,
};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use std::sync::Arc;

/// Opaque owner of one live generation cell. Holding it keeps the map entry reachable, which
/// is what separates a live entry from a dead one during a sweep measurement.
#[derive(Debug)]
#[must_use]
pub struct ProbeHandle(Arc<CollectionGeneration>);

fn attribute(index: usize) -> CollectionAttribute {
    match index % 6 {
        0 => CollectionAttribute::Bundle,
        1 => CollectionAttribute::Input,
        2 => CollectionAttribute::Output,
        3 => CollectionAttribute::List,
        4 => CollectionAttribute::Repeat,
        _ => CollectionAttribute::State,
    }
}

fn node(epoch: u64, owner_session_uid: i64, node_pointer: u64) -> NodeIdentity {
    NodeIdentity {
        epoch,
        owner_session_uid,
        node_pointer,
    }
}

/// Acquires the generation cell for a synthetic identity through the production path.
pub fn acquire(
    epoch: u64,
    owner_session_uid: i64,
    node_pointer: u64,
    attribute_index: usize,
) -> Result<ProbeHandle> {
    Ok(ProbeHandle(identity::collection_generation(
        &CollectionIdentity {
            node: node(epoch, owner_session_uid, node_pointer),
            attribute: attribute(attribute_index),
        },
    )?))
}

/// Reads a held cell's current generation.
#[must_use]
pub fn generation_of(handle: &ProbeHandle) -> u64 {
    handle.0.current()
}

/// Runs the production node invalidation scan over the whole map.
pub fn invalidate_node(epoch: u64, owner_session_uid: i64, node_pointer: u64) -> Result<()> {
    identity::invalidate_node_generations(&node(epoch, owner_session_uid, node_pointer))
}

/// Clears the map exactly as a document transition does.
pub fn clear() -> Result<()> {
    identity::clear_document_cache()
}

/// Current map size, including entries whose cells are already dead.
pub fn map_len() -> Result<usize> {
    let Some(cache) = COLLECTION_GENERATIONS.get() else {
        return Ok(0);
    };
    let cache = match cache.lock() {
        Ok(generations) => generations,
        Err(poisoned) => {
            runtime::mark_runtime_poisoned();
            drop(poisoned);
            return Err(BlError::DependencyError(
                "node item generation cache mutex is poisoned".into(),
            ));
        }
    };
    Ok(cache.generations.len())
}
