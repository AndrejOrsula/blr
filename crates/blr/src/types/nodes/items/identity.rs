//! Node item identity, generation cache, and collection delta checks.

#[cfg(any(test, blr_perf_probe))]
use super::key::NodeItemKey;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::types::objects::mesh_geometry;
use crate::utils::python_helpers;
use pyo3::exceptions::{PyIndexError, PyTypeError};
use pyo3::intern;
use pyo3::prelude::{Bound, Py, PyAny};
use pyo3::types::PyAnyMethods;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[cfg(any(test, blr_perf_probe))]
use pyo3::prelude::Python;
#[cfg(any(test, blr_perf_probe))]
use pyo3::types::{PyDict, PyDictMethods};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemKind {
    GeometryNodeClosureToList,
    NodeClosureInput,
    NodeClosureOutput,
    NodeCombineBundle,
    NodeEvaluateClosureInput,
    NodeEvaluateClosureOutput,
    NodeSeparateBundle,
    Repeat,
    SimulationState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ItemCapability {
    Name,
    SocketType,
    StructureType,
    AttributeDomain,
    Identifier,
}

impl ItemKind {
    pub(super) fn supports(self, capability: ItemCapability) -> bool {
        match capability {
            ItemCapability::Name | ItemCapability::SocketType => true,
            ItemCapability::StructureType => !matches!(self, Self::Repeat | Self::SimulationState),
            ItemCapability::AttributeDomain => matches!(self, Self::SimulationState),
            ItemCapability::Identifier => matches!(self, Self::GeometryNodeClosureToList),
        }
    }

    /// The exact Blender RNA node class that owns this item collection. Repeat and simulation
    /// signatures live on their OUTPUT nodes; the INPUT nodes only mirror the resulting sockets.
    pub(super) fn node_rna_identifier(self) -> &'static str {
        match self {
            Self::GeometryNodeClosureToList => "GeometryNodeClosureToList",
            Self::NodeClosureInput | Self::NodeClosureOutput => "NodeClosureOutput",
            Self::NodeCombineBundle => "NodeCombineBundle",
            Self::NodeEvaluateClosureInput | Self::NodeEvaluateClosureOutput => {
                "NodeEvaluateClosure"
            }
            Self::NodeSeparateBundle => "NodeSeparateBundle",
            Self::Repeat => "GeometryNodeRepeatOutput",
            Self::SimulationState => "GeometryNodeSimulationOutput",
        }
    }

    pub(super) fn collection_attribute(self) -> CollectionAttribute {
        match self {
            Self::GeometryNodeClosureToList => CollectionAttribute::List,
            Self::NodeClosureInput | Self::NodeEvaluateClosureInput => CollectionAttribute::Input,
            Self::NodeClosureOutput | Self::NodeEvaluateClosureOutput => {
                CollectionAttribute::Output
            }
            Self::NodeCombineBundle | Self::NodeSeparateBundle => CollectionAttribute::Bundle,
            Self::Repeat => CollectionAttribute::Repeat,
            Self::SimulationState => CollectionAttribute::State,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum CollectionAttribute {
    Bundle,
    Input,
    Output,
    List,
    Repeat,
    State,
}

impl CollectionAttribute {
    pub(super) fn from_name(name: &str) -> Result<Self> {
        match name {
            "bundle_items" => Ok(Self::Bundle),
            "input_items" => Ok(Self::Input),
            "output_items" => Ok(Self::Output),
            "list_items" => Ok(Self::List),
            "repeat_items" => Ok(Self::Repeat),
            "state_items" => Ok(Self::State),
            _ => Err(BlError::ValueError(format!(
                "unsupported node item collection '{name}'"
            ))),
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Bundle => "bundle_items",
            Self::Input => "input_items",
            Self::Output => "output_items",
            Self::List => "list_items",
            Self::Repeat => "repeat_items",
            Self::State => "state_items",
        }
    }
}

/// Stable identity for one logical node.
///
/// `node_pointer` is only a locator. Creation captures the owning tree through dynamic `id_data`;
/// every later use re-acquires the node from that tree, checks the current RNA type witness, and
/// proves membership in the tree's `nodes` collection before any item collection is read. The
/// document epoch is process-wide because independent sessions alias Blender's one current
/// document.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct NodeIdentity {
    pub(super) epoch: u64,
    pub(super) owner_session_uid: i64,
    pub(super) node_pointer: u64,
}

/// RNA type witness paired with the node address locator. The pointer is never used without this
/// witness and tree-membership proof because Blender may reuse an address after deletion.
#[derive(Debug, Clone)]
pub(super) struct NodeLocator {
    pub(super) node_pointer: u64,
    pub(super) rna_identifier: String,
    pub(super) index_hint: Arc<AtomicUsize>,
}

impl PartialEq for NodeLocator {
    fn eq(&self, other: &Self) -> bool {
        self.node_pointer == other.node_pointer && self.rna_identifier == other.rna_identifier
    }
}
impl Eq for NodeLocator {}

/// Stable observable identity for one dynamic item within its collection.
///
/// Blender 5.2 reallocates the backing array when a dynamic item collection changes, so an
/// existing item's `as_pointer()` value is not stable across `new`, `remove`, `clear`, or
/// `move`. Item names are uniquified by Blender within a collection; pairing the name with the
/// socket type also catches a type substitution while proving collection deltas.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ItemIdentity {
    name: String,
    socket_type: String,
}

/// Stable identity for one logical item collection.
///
/// Blender may create a new Python proxy for each collection attribute read, so neither the
/// collection proxy nor the owning node proxy is identity. The node's RNA address is retained as
/// a validated locator and is qualified by the document epoch, owning tree session UID, RNA type
/// witness, and collection attribute.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct CollectionIdentity {
    pub(super) node: NodeIdentity,
    pub(super) attribute: CollectionAttribute,
}

/// Per-collection generation state. This is deliberately host-testable without Python.
#[derive(Debug, Default)]
pub(super) struct CollectionGeneration {
    pub(super) current: AtomicU64,
    /// Set once, before the safe facade removes the owning node. A retired cell is never reissued
    /// for a later lookup: Blender can reuse the removed node's address for a replacement node.
    pub(super) retired: AtomicBool,
}

impl CollectionGeneration {
    pub(super) fn current(&self) -> u64 {
        self.current.load(Ordering::Acquire)
    }

    pub(super) fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    pub(super) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    pub(super) fn bump(&self) -> Result<u64> {
        let mut generation = self.current.load(Ordering::Acquire);
        loop {
            let next = generation.checked_add(1).ok_or_else(|| {
                BlError::ValueError("node item collection generation overflowed".into())
            })?;
            match self.current.compare_exchange_weak(
                generation,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(next),
                Err(observed) => generation = observed,
            }
        }
    }
}

#[derive(Default)]
pub(super) struct CollectionGenerationCache {
    pub(super) generations: HashMap<CollectionIdentity, Weak<CollectionGeneration>>,
    pub(super) by_node: HashMap<NodeIdentity, Vec<CollectionIdentity>>,
    misses_since_sweep: usize,
    #[cfg(test)]
    pub(super) sweep_scans: usize,
}

pub(super) static COLLECTION_GENERATIONS: OnceLock<Mutex<CollectionGenerationCache>> =
    OnceLock::new();

pub(super) fn collection_generation(
    identity: &CollectionIdentity,
) -> Result<Arc<CollectionGeneration>> {
    let cache = COLLECTION_GENERATIONS.get_or_init(|| {
        runtime::invalidation::register_document_cache(
            runtime::invalidation::DocumentCache::NodeItems,
            clear_document_cache,
        );
        Mutex::new(CollectionGenerationCache::default())
    });
    let mut cache = match cache.lock() {
        Ok(generations) => generations,
        Err(poisoned) => {
            runtime::mark_runtime_poisoned();
            drop(poisoned);
            return Err(BlError::DependencyError(
                "node item generation cache mutex is poisoned".into(),
            ));
        }
    };
    if let Some(generation) = cache.generations.get(identity).and_then(Weak::upgrade)
        && !generation.is_retired()
    {
        return Ok(generation);
    }

    // A retired hit belongs to a removed node whose address may now locate a replacement. Treat
    // it as a miss: the insert below replaces the entry, while handles of the removed node keep
    // their retired cell.
    //
    // Reclaim entries whose collections are gone. Without this the map keeps one entry per distinct
    // (document epoch, tree UID, node locator, attribute) pair for the process lifetime. Dropping
    // them is safe: every live key retains its Arc state, and a later identity miss starts a fresh
    // generation. Only a miss pays for the sweep.
    cache.misses_since_sweep += 1;
    let sweep_interval = cache.generations.len().max(64);
    if cache.misses_since_sweep >= sweep_interval {
        #[cfg(test)]
        {
            cache.sweep_scans += cache.generations.len();
        }
        cache.generations.retain(|_, weak| weak.strong_count() > 0);
        let live: HashSet<_> = cache.generations.keys().cloned().collect();
        cache.by_node.retain(|_, identities| {
            identities.retain(|identity| live.contains(identity));
            !identities.is_empty()
        });
        cache.misses_since_sweep = 0;
    }

    let generation = Arc::new(CollectionGeneration::default());
    cache
        .generations
        .insert(identity.clone(), Arc::downgrade(&generation));
    let node_identities = cache.by_node.entry(identity.node.clone()).or_default();
    if !node_identities.contains(identity) {
        node_identities.push(identity.clone());
    }
    Ok(generation)
}

/// Clears every document-owned node-item generation before Blender replaces its data.
pub(crate) fn clear_document_cache() -> Result<()> {
    if let Some(cache) = COLLECTION_GENERATIONS.get() {
        let mut cache = match cache.lock() {
            Ok(generations) => generations,
            Err(poisoned) => {
                runtime::mark_runtime_poisoned();
                drop(poisoned);
                return Err(BlError::DependencyError(
                    "node item generation cache mutex is poisoned".into(),
                ));
            }
        };
        cache.generations.clear();
        cache.by_node.clear();
        cache.misses_since_sweep = 0;
    }
    Ok(())
}

/// Seeds a real lookup and returns its post-transition behavioral assertion.
/// Caller must run in an isolated test process.
#[cfg(test)]
pub(crate) fn document_cache_probe_for_test() -> impl FnOnce() -> Result<()> {
    let identity = CollectionIdentity {
        node: NodeIdentity {
            epoch: 1,
            owner_session_uid: 34,
            node_pointer: 34,
        },
        attribute: CollectionAttribute::State,
    };
    let old = collection_generation(&identity).expect("generation cache available");
    old.bump().expect("seed generation");
    assert!(
        Arc::ptr_eq(
            &old,
            &collection_generation(&identity).expect("generation cache available")
        ),
        "generation cache reuses the live entry"
    );
    move || {
        let fresh = collection_generation(&identity).expect("generation cache available");
        assert!(
            !Arc::ptr_eq(&old, &fresh),
            "cleared cache returns a fresh entry"
        );
        assert_eq!(fresh.current(), 0, "fresh generation starts at zero");
        assert_eq!(old.current(), 1, "clearing does not mutate a retained Arc");
        Ok(())
    }
}

/// Untimed ordering proof shared by the isolated host test and the manual probe child.
/// The caller must supply a fresh process; this intentionally activates process-lifetime state.
#[cfg(any(test, blr_perf_probe))]
pub(super) fn stale_key_runtime_oracle_impl(py: Python<'_>) -> Result<()> {
    use std::ffi::CString;

    let modules = py.import("sys")?.getattr("modules")?;
    if modules.contains("bpy")? {
        return Err(BlError::ValueError(
            "PERF-06 runtime oracle requires a fresh process without an imported bpy".into(),
        ));
    }
    let fake_bpy = CString::new(concat!(
        "import sys, types\n",
        "fake_bpy = types.SimpleNamespace()\n",
        "fake_bpy.app = types.SimpleNamespace()\n",
        "fake_bpy.app.version = (5, 3, 0)\n",
        "fake_bpy.app.handlers = types.SimpleNamespace()\n",
        "fake_bpy.app.handlers.load_pre = []\n",
        "fake_bpy.app.handlers.load_post = []\n",
        "fake_bpy.app.handlers.load_post_fail = []\n",
        "def persistent(callback):\n",
        "    callback._bpy_persistent = None\n",
        "    return callback\n",
        "fake_bpy.app.handlers.persistent = persistent\n",
        "fake_bpy.data = types.SimpleNamespace()\n",
        "fake_bpy.ops = types.SimpleNamespace()\n",
        "fake_bpy.ops.wm = types.SimpleNamespace()\n",
        "sys.modules['bpy'] = fake_bpy\n",
    ))
    .expect("fake bpy source has no interior NUL");
    py.run(fake_bpy.as_c_str(), None, None)?;

    let session = runtime::BlenderSession::from_attached(py)?;
    let initial_epoch = session.current_document_epoch()?;
    assert_eq!(initial_epoch, 1, "attach starts at document epoch 1");

    let globals = PyDict::new(py);
    py.run(
        c"calls = []\nclass Trap:\n    def __getattribute__(self, name):\n        calls.append(name)\n        return object.__getattribute__(self, name)\ntrap = Trap()\n",
        Some(&globals),
        None,
    )?;
    let owner_tree = globals
        .get_item("trap")?
        .ok_or_else(|| BlError::ValueError("test trap was not created".into()))?
        .unbind();
    let identity = NodeIdentity {
        epoch: initial_epoch,
        owner_session_uid: 102,
        node_pointer: 103,
    };
    let collection_identity = CollectionIdentity {
        node: identity.clone(),
        attribute: CollectionAttribute::Bundle,
    };
    let state = collection_generation(&collection_identity)?;
    let key = NodeItemKey {
        owner_tree,
        locator: NodeLocator {
            node_pointer: identity.node_pointer,
            rna_identifier: "NodeCombineBundle".into(),
            index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
        },
        collection_identity,
        generation: state.current(),
        state: Arc::clone(&state),
        index: 0,
        kind: ItemKind::NodeCombineBundle,
    };

    let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
    let handler_counts = (
        handlers.getattr("load_pre")?.len()?,
        handlers.getattr("load_post")?.len()?,
    );
    assert_eq!(handler_counts, (1, 1), "one handler per load phase");
    handlers.getattr("load_pre")?.get_item(0)?.call0()?;
    handlers.getattr("load_post")?.get_item(0)?.call0()?;
    let next_epoch = session.current_document_epoch()?;
    assert_eq!(next_epoch, initial_epoch + 1, "a load advances the epoch");

    let access = session.access(py)?;
    let error = key
        .name(access)
        .expect_err("a key retained across load callbacks must be stale");
    assert!(
        matches!(
            error,
            BlError::StaleDocument {
                expected_epoch,
                actual_epoch: Some(actual_epoch),
            } if expected_epoch == initial_epoch && actual_epoch == initial_epoch + 1
        ),
        "stale key must name both epochs: {error:?}"
    );
    let calls = globals
        .get_item("calls")?
        .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
    assert_eq!(calls.len()?, 0, "stale key must not touch the owner tree");

    drop(key);
    drop(state);
    clear_document_cache()?;
    Ok(())
}
/// Invalidates and retires all item collections belonging to `node` before the node is removed
/// from Blender. Retirement is permanent for the issued cells; see the module validity notes.
pub(crate) fn invalidate_node_generations(identity: &NodeIdentity) -> Result<()> {
    let Some(cache) = COLLECTION_GENERATIONS.get() else {
        return Ok(());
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
    if let Some(collections) = cache.by_node.get(identity) {
        let collections = collections.clone();
        let mut active = Vec::new();
        for collection_identity in collections {
            if let Some(generation) = cache
                .generations
                .get(&collection_identity)
                .and_then(Weak::upgrade)
            {
                // Invalidation is deliberately conservative and happens before Python removal.
                // Retire first so an overflow, which is returned without invoking Blender, still
                // leaves no reusable cell for the removed node.
                generation.retire();
                active.push(generation);
            }
        }
        let mut first_error = None;
        for generation in active {
            if let Err(error) = generation.bump()
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        return first_error.map_or(Ok(()), Err);
    }
    Ok(())
}

pub(super) fn retired_node_error(handle: &str) -> BlError {
    BlError::ValueError(format!(
        "{handle} belongs to a node removed through the safe facade; fetch the collection again \
         from a live node"
    ))
}

fn capture_node_identity<'py>(
    node: &Bound<'py, PyAny>,
    epoch: u64,
) -> Result<(NodeIdentity, NodeLocator, Bound<'py, PyAny>)> {
    let py = node.py();
    let owner = node.getattr(intern!(py, "id_data"))?;
    let owner_session_uid: i64 = owner.getattr(intern!(py, "session_uid"))?.extract()?;
    let node_pointer: u64 = node.call_method0(intern!(py, "as_pointer"))?.extract()?;
    let rna_identifier: String = node
        .getattr(intern!(py, "bl_rna"))?
        .getattr(intern!(py, "identifier"))?
        .extract()?;
    Ok((
        NodeIdentity {
            epoch,
            owner_session_uid,
            node_pointer,
        },
        NodeLocator {
            node_pointer,
            rna_identifier,
            index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
        },
        owner,
    ))
}

fn node_matches(candidate: &Bound<'_, PyAny>, locator: &NodeLocator) -> Result<bool> {
    let py = candidate.py();
    let pointer: u64 = candidate
        .call_method0(intern!(py, "as_pointer"))?
        .extract()?;
    if pointer != locator.node_pointer {
        return Ok(false);
    }
    let witness: String = candidate
        .getattr(intern!(py, "bl_rna"))?
        .getattr(intern!(py, "identifier"))?
        .extract()?;
    Ok(witness == locator.rna_identifier)
}

pub(super) fn locate_node<'py>(
    tree: &Bound<'py, PyAny>,
    locator: &NodeLocator,
) -> Result<(usize, Bound<'py, PyAny>)> {
    let py = tree.py();
    let nodes = tree.getattr(intern!(py, "nodes"))?;
    let hint = locator.index_hint.load(Ordering::Acquire);
    if hint != usize::MAX {
        match nodes.get_item(hint) {
            Ok(candidate) if node_matches(&candidate, locator)? => return Ok((hint, candidate)),
            Ok(_) => {}
            Err(error) if error.is_instance_of::<PyIndexError>(py) => {}
            Err(error)
                if error.is_instance_of::<PyTypeError>(py)
                    && error.to_string().contains("not subscriptable") => {}
            Err(error) => return Err(error.into()),
        }
    }
    for (index, candidate) in nodes.try_iter()?.enumerate() {
        let candidate = candidate?;
        if node_matches(&candidate, locator)? {
            locator.index_hint.store(index, Ordering::Release);
            return Ok((index, candidate));
        }
    }
    Err(node_membership_error(locator))
}

fn prove_node_membership(tree: &Bound<'_, PyAny>, locator: &NodeLocator) -> Result<()> {
    locate_node(tree, locator).map(|_| ())
}

fn node_membership_error(locator: &NodeLocator) -> BlError {
    BlError::ValueError(format!(
        "node '{}' is not a member of its owning node tree",
        locator.rna_identifier
    ))
}

pub(super) fn reacquire_node<'py>(
    tree: &Bound<'py, PyAny>,
    locator: &NodeLocator,
) -> Result<Bound<'py, PyAny>> {
    locate_node(tree, locator).map(|(_, candidate)| candidate)
}

pub(super) fn capture_collection_identity(
    node: &Bound<'_, PyAny>,
    attribute: &str,
    kind: ItemKind,
) -> Result<(CollectionIdentity, NodeLocator, Py<PyAny>)> {
    // Document liveness is a Rust-only check. It must run before any Python access on the
    // caller's generated node wrapper: a stale wrapper may point at freed Blender RNA storage.
    let epoch = runtime::current_document_epoch()?;
    validate_item_kind(node, attribute, kind)?;
    let attribute = CollectionAttribute::from_name(attribute)?;
    let (node_identity, locator, owner) = capture_node_identity(node, epoch)?;
    prove_node_membership(&owner, &locator)?;
    Ok((
        CollectionIdentity {
            node: node_identity,
            attribute,
        },
        locator,
        owner.unbind(),
    ))
}

/// Captures and validates a node against a particular tree for `NodeTreeExt::remove_node`.
pub(crate) fn node_identity_for_tree(
    tree: &Bound<'_, PyAny>,
    node: &Bound<'_, PyAny>,
) -> Result<NodeIdentity> {
    let epoch = runtime::current_document_epoch()?;
    let (identity, locator, owner) = capture_node_identity(node, epoch)?;
    let py = tree.py();
    let tree_session_uid: i64 = tree.getattr(intern!(py, "session_uid"))?.extract()?;
    if identity.owner_session_uid != tree_session_uid {
        return Err(BlError::ValueError(
            "node belongs to a different node tree".into(),
        ));
    }
    // Use the node's current id_data for the ownership witness as well as the supplied tree. This
    // catches a stale/foreign tree proxy even when both happen to expose similarly named nodes.
    prove_node_membership(&owner, &locator)?;
    prove_node_membership(tree, &locator)?;
    Ok(identity)
}

/// Proves that a caller-provided item family agrees with the live node's exact RNA identifier and
/// collection attribute. Generated wrappers can be forged from arbitrary Python objects, so the
/// Rust `ItemKind` witness is never trusted on its own at a mutation boundary.
pub(super) fn validate_item_kind(
    node: &Bound<'_, PyAny>,
    attr: &str,
    kind: ItemKind,
) -> Result<()> {
    let expected_attribute = kind.collection_attribute();
    let actual_attribute = CollectionAttribute::from_name(attr)?;
    if actual_attribute != expected_attribute {
        return Err(BlError::ValueError(format!(
            "node item family {kind:?} requires collection '{}', got '{attr}'",
            expected_attribute.name()
        )));
    }

    let py = node.py();
    let actual_identifier: String = node
        .getattr(intern!(py, "bl_rna"))?
        .getattr(intern!(py, "identifier"))?
        .extract()?;
    let expected_identifier = kind.node_rna_identifier();
    if actual_identifier != expected_identifier {
        return Err(BlError::TypeError(format!(
            "node item family {kind:?} requires RNA node '{expected_identifier}', got '{actual_identifier}'"
        )));
    }
    Ok(())
}

pub(super) fn item_pointer(item: &Bound<'_, PyAny>) -> Result<u64> {
    Ok(item
        .call_method0(intern!(item.py(), "as_pointer"))?
        .extract()?)
}

pub(super) fn item_identity(item: &Bound<'_, PyAny>) -> Result<ItemIdentity> {
    let py = item.py();
    Ok(ItemIdentity {
        name: item.getattr(intern!(py, "name"))?.extract()?,
        socket_type: item.getattr(intern!(py, "socket_type"))?.extract()?,
    })
}

pub(super) fn collection_item_identities(
    collection: &Bound<'_, PyAny>,
) -> Result<Vec<ItemIdentity>> {
    collection
        .try_iter()?
        .map(|item| item_identity(&item?))
        .collect()
}

/// Finds the item returned by `new` while proving that the collection contains exactly the
/// pre-existing stable identities plus that one item. The returned RNA pointer is retained as an
/// additional immediate-handle check when available, but is not used for pre-existing items:
/// Blender reallocates their storage as part of the same mutation.
pub(super) fn exact_created_item<'py>(
    collection: &Bound<'py, PyAny>,
    expected_before: &[ItemIdentity],
    returned_identity: &ItemIdentity,
    returned_pointer: Option<u64>,
) -> Result<Bound<'py, PyAny>> {
    if expected_before.contains(returned_identity) {
        return Err(BlError::ValueError(
            "node item rollback returned a pre-existing stable identity".to_string(),
        ));
    }

    let mut remaining = expected_before.to_vec();
    let mut created_item = None;
    for item in collection.try_iter()? {
        let item = item?;
        let identity = item_identity(&item)?;
        // Collection iteration yields fresh Python proxies. Match the returned item by its
        // stable name/type descriptor; pointer equality is intentionally not required because
        // every pre-existing item may have moved in Blender's reallocated backing array.
        let is_created = identity == *returned_identity;
        if is_created {
            if created_item.is_some() {
                return Err(BlError::ValueError(
                    "node item rollback found duplicate created stable identities".to_string(),
                ));
            }
            created_item = Some(item);
            continue;
        }

        let Some(index) = remaining
            .iter()
            .position(|candidate| *candidate == identity)
        else {
            return Err(BlError::ValueError(format!(
                "node item rollback found an unexpected stable identity {identity:?}"
            )));
        };
        remaining.remove(index);
    }

    if !remaining.is_empty() {
        return Err(BlError::ValueError(format!(
            "node item rollback lost pre-existing stable identities {remaining:?}"
        )));
    }
    // If the returned pointer was available, require the exact returned handle to still be the
    // item selected above. This check is only meaningful before another collection mutation, and
    // remains useful for detecting a substituted `new()` return value.
    if let (Some(pointer), Some(target)) = (returned_pointer, created_item.as_ref())
        && item_pointer(target)? != pointer
    {
        return Err(BlError::ValueError(format!(
            "node item rollback returned stable identity {returned_identity:?} at an unexpected RNA pointer (expected {pointer})"
        )));
    }
    created_item.ok_or_else(|| {
        BlError::ValueError(
            "node item rollback could not prove the exact stable item returned by new()"
                .to_string(),
        )
    })
}

/// Removes the exact item created by `items_new`, but only after proving that no unrelated item
/// was added or removed.  This inverse is intentionally guarded: a post-create readback failure
/// must never turn an uncertain collection delta into an unrelated deletion.
pub(super) fn remove_created_item(
    collection: &Bound<'_, PyAny>,
    created: &Py<PyAny>,
    expected_before: &[ItemIdentity],
    integrity: impl Fn() -> Result<()>,
) -> Result<()> {
    let py = collection.py();
    let created = created.bind(py);
    let returned_identity = item_identity(created)?;
    // Pointer extraction is supplementary. The stable descriptor remains valid across Blender's
    // collection reallocation and is the primary cleanup witness.
    let returned_pointer = item_pointer(created).ok();
    let target = exact_created_item(
        collection,
        expected_before,
        &returned_identity,
        returned_pointer,
    )?;
    mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    let result =
        mesh_geometry::fenced(|| collection.call_method1(intern!(py, "remove"), (&target,)));
    python_helpers::finish_with_cleanup(result, integrity())?;

    let after = collection_item_identities(collection)?;
    if after.contains(&returned_identity) {
        return Err(BlError::ValueError(format!(
            "node item rollback target {returned_identity:?} remained after removal"
        )));
    }
    if !same_item_identities(expected_before, &after) {
        return Err(BlError::ValueError(format!(
            "node item rollback changed unrelated identity (expected {expected_before:?}, got {after:?})"
        )));
    }
    Ok(())
}

pub(super) fn collection_item_index(
    collection: &Bound<'_, PyAny>,
    target: &Bound<'_, PyAny>,
) -> Result<usize> {
    let target_identity = item_identity(target)?;
    for (index, item) in collection.try_iter()?.enumerate() {
        if item_identity(&item?)? == target_identity {
            return Ok(index);
        }
    }
    Err(BlError::ValueError(
        "node item collection did not retain the stable item returned by new()".to_string(),
    ))
}

pub(super) fn validate_item_collection(
    expected: &[ItemIdentity],
    actual: &[ItemIdentity],
    operation: &str,
) -> Result<()> {
    if expected == actual {
        return Ok(());
    }
    Err(BlError::ValueError(format!(
        "node item {operation} postcondition changed the collection unexpectedly (expected {expected:?}, got {actual:?})"
    )))
}

pub(super) fn item_identity_counts(identities: &[ItemIdentity]) -> HashMap<ItemIdentity, usize> {
    let mut counts = HashMap::new();
    for identity in identities {
        *counts.entry(identity.clone()).or_insert(0) += 1;
    }
    counts
}

pub(super) fn same_item_identities(left: &[ItemIdentity], right: &[ItemIdentity]) -> bool {
    item_identity_counts(left) == item_identity_counts(right)
}

pub(super) fn validate_item_creation(
    before: &[ItemIdentity],
    after: &[ItemIdentity],
    returned_identity: &ItemIdentity,
) -> Result<()> {
    if before.contains(returned_identity) {
        return Err(BlError::ValueError(format!(
            "node item factory returned pre-existing stable identity {returned_identity:?}"
        )));
    }

    let mut remaining = before.to_vec();
    let mut added = Vec::new();
    for identity in after {
        if let Some(index) = remaining.iter().position(|candidate| candidate == identity) {
            remaining.remove(index);
        } else {
            added.push(identity.clone());
        }
    }
    if !remaining.is_empty() {
        return Err(BlError::ValueError(format!(
            "node item factory removed pre-existing stable identities {remaining:?}"
        )));
    }
    if added.len() != 1 || added[0] != *returned_identity {
        return Err(BlError::ValueError(format!(
            "node item factory stable identity mismatch (expected sole addition {returned_identity:?}, got {added:?})"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ItemIdentity;

    #[test]
    fn item_creation_oracle_requires_one_returned_addition_and_no_removals() {
        let before = [
            ItemIdentity {
                name: "one".into(),
                socket_type: "FLOAT".into(),
            },
            ItemIdentity {
                name: "two".into(),
                socket_type: "FLOAT".into(),
            },
        ];
        let created = ItemIdentity {
            name: "three".into(),
            socket_type: "FLOAT".into(),
        };
        let mut after = before.to_vec();
        after.push(created.clone());
        super::validate_item_creation(&before, &after, &created)
            .expect("one returned item was added");
        // A factory returning an existing item while adding a different one cannot claim the
        // added item as owned.
        assert!(
            super::validate_item_creation(&before, &after, &before[0]).is_err(),
            "factory cannot claim a pre-existing item"
        );
        // Collateral additions and removals invalidate ownership before cleanup registration.
        let collateral = ItemIdentity {
            name: "four".into(),
            socket_type: "FLOAT".into(),
        };
        let mut with_collateral = after.clone();
        with_collateral.push(collateral);
        assert!(
            super::validate_item_creation(&before, &with_collateral, &created).is_err(),
            "factory rejects collateral additions"
        );
        assert!(
            super::validate_item_creation(&before, &[before[0].clone(), created.clone()], &created)
                .is_err(),
            "factory rejects removal of a pre-existing item"
        );
        assert!(
            super::validate_item_creation(&before, &before, &created).is_err(),
            "factory rejects a missing addition"
        );
    }
}
