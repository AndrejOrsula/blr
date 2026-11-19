//! Runtime-owned registry of document-scoped caches and the evaluated-mesh dispatch fence.
//!
//! Feature modules own their caches; the process runtime owns when and in which order they are
//! invalidated. Each cache registers its hooks here when its storage is first created, so the
//! runtime never names a feature module. A cache that has not registered has never held state, and
//! skipping it is exactly what its own hook would do. Registration is idempotent: a family keeps
//! the first function pointer registered for it.

use crate::foundation::error::BlError;
use crate::foundation::python_helpers;
use crate::foundation::result::Result;
use std::result;
use std::sync::OnceLock;

/// Distinguishes a fence which stopped before calling Blender from a call that was attempted.
///
/// A dispatched operation can still have changed Blender when it returns an error, and its
/// trailing fence can fail after a successful call. Both belong to `Attempted`.
#[must_use = "dispatch outcome must be classified or converted to a result"]
pub(crate) enum DispatchOutcome<T> {
    Blocked(BlError),
    Attempted(Result<T>),
}

impl<T> DispatchOutcome<T> {
    pub(crate) fn into_result(self) -> Result<T> {
        match self {
            Self::Blocked(error) => Err(error),
            Self::Attempted(result) => result,
        }
    }

    pub(crate) fn map_attempted<U>(
        self,
        map: impl FnOnce(Result<T>) -> Result<U>,
    ) -> DispatchOutcome<U> {
        match self {
            Self::Blocked(error) => DispatchOutcome::Blocked(error),
            Self::Attempted(result) => DispatchOutcome::Attempted(map(result)),
        }
    }
}

/// Clears one document-owned cache family before Blender replaces its current document.
pub(crate) type DocumentCacheHook = fn() -> Result<()>;

/// Document-owned cache families, cleared in declaration order after override invalidation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DocumentCache {
    /// Object mode snapshots followed by evaluated-mesh slots.
    Objects,
    /// Node-item collection generations.
    NodeItems,
    /// Physics ownership maps.
    Physics,
}

impl DocumentCache {
    /// Every family in clearing order.
    pub(crate) const ORDER: [Self; 3] = [Self::Objects, Self::NodeItems, Self::Physics];

    const fn index(self) -> usize {
        match self {
            Self::Objects => 0,
            Self::NodeItems => 1,
            Self::Physics => 2,
        }
    }
}

/// Owner-thread temporary context override registry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OverrideHooks {
    /// Reports whether the owner thread has a live or in-progress override; `true` when unknown.
    pub(crate) has_active: fn() -> bool,
    /// Fails every override without calling `__exit__`; returns whether any override was live.
    pub(crate) invalidate_all: fn() -> bool,
}

/// Process-wide evaluated-mesh reservation registry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EvaluatedMeshHooks {
    /// Checks registry liveness without changing any reservation.
    pub(crate) ensure_healthy: fn() -> Result<()>,
    /// Poisons every outstanding reservation after a possible dependency-graph change.
    pub(crate) invalidate_all: fn() -> Result<()>,
}

/// One registry instance. The process uses [`REGISTRY`]; unit tests build their own.
struct InvalidationRegistry {
    overrides: OnceLock<OverrideHooks>,
    document_caches: [OnceLock<DocumentCacheHook>; DocumentCache::ORDER.len()],
    evaluated_meshes: OnceLock<EvaluatedMeshHooks>,
}

impl InvalidationRegistry {
    const fn new() -> Self {
        Self {
            overrides: OnceLock::new(),
            document_caches: [const { OnceLock::new() }; DocumentCache::ORDER.len()],
            evaluated_meshes: OnceLock::new(),
        }
    }

    fn has_active_overrides(&self) -> bool {
        self.overrides
            .get()
            .is_some_and(|hooks| (hooks.has_active)())
    }

    fn invalidate_overrides(&self) -> bool {
        self.overrides
            .get()
            .is_some_and(|hooks| (hooks.invalidate_all)())
    }

    /// Calls every registered document cache hook in [`DocumentCache::ORDER`], whatever order the
    /// hooks registered in, and returns each result in that order.
    fn clear_document_caches(&self) -> Vec<Result<()>> {
        DocumentCache::ORDER
            .iter()
            .filter_map(|cache| self.document_caches[cache.index()].get())
            .map(|hook| hook())
            .collect()
    }

    fn ensure_evaluated_meshes_healthy(&self) -> Result<()> {
        self.evaluated_meshes
            .get()
            .map_or(Ok(()), |hooks| (hooks.ensure_healthy)())
    }

    fn invalidate_evaluated_meshes(&self) -> Result<()> {
        self.evaluated_meshes
            .get()
            .map_or(Ok(()), |hooks| (hooks.invalidate_all)())
    }
}

static REGISTRY: InvalidationRegistry = InvalidationRegistry::new();

/// Registers the temporary context override registry.
pub(crate) fn register_overrides(hooks: OverrideHooks) {
    let _ = REGISTRY.overrides.set(hooks);
}

/// Registers one document-owned cache family.
pub(crate) fn register_document_cache(cache: DocumentCache, hook: DocumentCacheHook) {
    let _ = REGISTRY.document_caches[cache.index()].set(hook);
}

/// Registers the evaluated-mesh reservation registry used by the dispatch fence.
pub(crate) fn register_evaluated_meshes(hooks: EvaluatedMeshHooks) {
    let _ = REGISTRY.evaluated_meshes.set(hooks);
}

/// Reports whether this owner thread has a live or in-progress context override.
pub(crate) fn has_active_overrides() -> bool {
    REGISTRY.has_active_overrides()
}

/// Invalidates all owner-thread context overrides; returns whether any override was live.
pub(crate) fn invalidate_overrides() -> bool {
    REGISTRY.invalidate_overrides()
}

/// Clears every registered document cache family in order and returns each result.
pub(crate) fn clear_document_caches() -> Vec<Result<()>> {
    REGISTRY.clear_document_caches()
}

/// Checks evaluated-mesh registry liveness without changing any reservation.
pub(crate) fn ensure_evaluated_mesh_registry_healthy() -> Result<()> {
    REGISTRY.ensure_evaluated_meshes_healthy()
}

/// Invalidates reservations after a dispatch and pairs that failure with the dispatch error.
pub(crate) fn invalidate_after_dispatch<T>(result: Result<T>) -> Result<T> {
    python_helpers::finish_with_cleanup(result, REGISTRY.invalidate_evaluated_meshes())
}

struct TrailingFence(bool);

impl Drop for TrailingFence {
    fn drop(&mut self) {
        if self.0 {
            let _ = REGISTRY.invalidate_evaluated_meshes();
        }
    }
}

/// Runs a Python dispatch with evaluated-mesh invalidation before and after it.
///
/// The leading fence prevents handlers from observing reservations made stale by the dispatch;
/// the trailing fence poisons reservations created by handlers during it. The trailing fence also
/// runs during unwinding. Invalidation failures are returned, paired with a dispatch error when
/// both fail, before callers perform post-dispatch readback.
pub(crate) fn fenced_outcome<T, E>(
    dispatch: impl FnOnce() -> result::Result<T, E>,
) -> DispatchOutcome<T>
where
    BlError: From<E>,
{
    if let Err(error) = REGISTRY.invalidate_evaluated_meshes() {
        return DispatchOutcome::Blocked(error);
    }
    let mut trailing_fence = TrailingFence(true);
    let result = dispatch().map_err(BlError::from);
    trailing_fence.0 = false;
    DispatchOutcome::Attempted(invalidate_after_dispatch(result))
}

/// [`fenced_outcome`] collapsed into one result.
pub(crate) fn fenced<T, E>(dispatch: impl FnOnce() -> result::Result<T, E>) -> Result<T>
where
    BlError: From<E>,
{
    fenced_outcome(dispatch).into_result()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static CALLS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    /// Records one hook call; only the node-item hook fails, to prove failures stay in order.
    fn record(name: &'static str) -> Result<()> {
        CALLS.lock().expect("call log").push(name);
        if name == "node_items" {
            Err(BlError::DependencyError("node items".to_owned()))
        } else {
            Ok(())
        }
    }

    fn objects() -> Result<()> {
        record("objects")
    }

    fn node_items() -> Result<()> {
        record("node_items")
    }

    fn physics() -> Result<()> {
        record("physics")
    }

    fn other_objects() -> Result<()> {
        record("other_objects")
    }

    #[test]
    fn empty_registry_skips_every_family() {
        let registry = InvalidationRegistry::new();
        assert!(
            !registry.has_active_overrides(),
            "empty registry has no active overrides"
        );
        assert!(
            !registry.invalidate_overrides(),
            "empty registry has no overrides to invalidate"
        );
        assert!(
            registry.clear_document_caches().is_empty(),
            "empty registry has no document cache results"
        );
        assert!(
            registry.ensure_evaluated_meshes_healthy().is_ok(),
            "empty registry has no evaluated meshes to check"
        );
        assert!(
            registry.invalidate_evaluated_meshes().is_ok(),
            "empty registry has no evaluated meshes to invalidate"
        );
    }

    #[test]
    fn document_caches_clear_in_declared_order_and_keep_the_first_hook() {
        let registry = InvalidationRegistry::new();
        // Register out of order, then try to replace a family's hook.
        let _ = registry.document_caches[DocumentCache::Physics.index()].set(physics);
        let _ = registry.document_caches[DocumentCache::NodeItems.index()].set(node_items);
        let _ = registry.document_caches[DocumentCache::Objects.index()].set(objects);
        let _ = registry.document_caches[DocumentCache::Objects.index()].set(other_objects);
        CALLS.lock().expect("call log").clear();
        let results = registry.clear_document_caches();
        assert_eq!(
            *CALLS.lock().expect("call log"),
            ["objects", "node_items", "physics"],
            "document cache hooks run in declared order"
        );
        assert_eq!(
            results.len(),
            3,
            "each registered cache hook returns a result"
        );
        assert!(results[0].is_ok(), "object cache hook succeeds");
        assert!(
            matches!(&results[1], Err(BlError::DependencyError(message)) if message == "node items"),
            "node item cache hook preserves its failure"
        );
        assert!(results[2].is_ok(), "physics cache hook succeeds");
    }
}
