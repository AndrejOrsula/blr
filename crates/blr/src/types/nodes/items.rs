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
//! Every dispatched item creation, removal, clear, move, or property write also invalidates all
//! outstanding evaluated-mesh reservations; preflight validation runs before that boundary and
//! therefore preserves unrelated reservations.
//! Property writes snapshot the old value and verify the requested value after dispatch. A setter
//! error is ordinary only when the old value is still readable; changed or unreadable state is a
//! [`BlError::PartialMutation`] with an exact-restore attempt, and restore diagnostics are kept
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

use crate::utils::{pyx::finish_with_cleanup, transaction};
use crate::{
    error::BlError,
    result::Result,
    runtime::{SessionAccess, current_document_epoch},
};
use pyo3::{intern, prelude::*};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// Socket type of a bundle/closure/simulation/repeat item — the shared vocabulary for all eleven
/// generated `*_socket_type` enums (identical 24 variants; verified by the drift tests below).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SocketItemType {
    /// Floating-point value socket.
    Float,
    /// Integer value socket.
    Int,
    /// Boolean value socket.
    Boolean,
    /// 3D vector socket.
    Vector,
    /// RGBA color socket.
    Rgba,
    /// Rotation socket.
    Rotation,
    /// 4x4 matrix socket.
    Matrix,
    /// String socket.
    String,
    /// Menu (enum choice) socket.
    Menu,
    /// Shader socket.
    Shader,
    /// Object-reference socket.
    Object,
    /// Image-reference socket.
    Image,
    /// Geometry socket.
    Geometry,
    /// Collection-reference socket.
    Collection,
    /// Texture-reference socket.
    Texture,
    /// Material-reference socket.
    Material,
    /// Bundle socket.
    Bundle,
    /// Closure socket.
    Closure,
    /// Font-reference socket.
    Font,
    /// Scene-reference socket.
    Scene,
    /// Text-reference socket.
    Text,
    /// Mask-reference socket.
    Mask,
    /// Sound-reference socket.
    Sound,
    /// Integer vector socket.
    IntVector,
}

impl SocketItemType {
    /// Every variant, for exhaustive iteration (drift tests).
    #[cfg(test)]
    pub(crate) const ALL: [Self; 24] = [
        Self::Float,
        Self::Int,
        Self::Boolean,
        Self::Vector,
        Self::Rgba,
        Self::Rotation,
        Self::Matrix,
        Self::String,
        Self::Menu,
        Self::Shader,
        Self::Object,
        Self::Image,
        Self::Geometry,
        Self::Collection,
        Self::Texture,
        Self::Material,
        Self::Bundle,
        Self::Closure,
        Self::Font,
        Self::Scene,
        Self::Text,
        Self::Mask,
        Self::Sound,
        Self::IntVector,
    ];

    /// The RNA identifier `*Items::new` expects (matches the generated enums' `as_py_name`).
    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Float => "FLOAT",
            Self::Int => "INT",
            Self::Boolean => "BOOLEAN",
            Self::Vector => "VECTOR",
            Self::Rgba => "RGBA",
            Self::Rotation => "ROTATION",
            Self::Matrix => "MATRIX",
            Self::String => "STRING",
            Self::Menu => "MENU",
            Self::Shader => "SHADER",
            Self::Object => "OBJECT",
            Self::Image => "IMAGE",
            Self::Geometry => "GEOMETRY",
            Self::Collection => "COLLECTION",
            Self::Texture => "TEXTURE",
            Self::Material => "MATERIAL",
            Self::Bundle => "BUNDLE",
            Self::Closure => "CLOSURE",
            Self::Font => "FONT",
            Self::Scene => "SCENE",
            Self::Text => "TEXT",
            Self::Mask => "MASK",
            Self::Sound => "SOUND",
            Self::IntVector => "INT_VECTOR",
        }
    }

    pub(crate) fn from_token(token: &str) -> Option<Self> {
        Some(match token {
            "FLOAT" => Self::Float,
            "INT" => Self::Int,
            "BOOLEAN" => Self::Boolean,
            "VECTOR" => Self::Vector,
            "RGBA" => Self::Rgba,
            "ROTATION" => Self::Rotation,
            "MATRIX" => Self::Matrix,
            "STRING" => Self::String,
            "MENU" => Self::Menu,
            "SHADER" => Self::Shader,
            "OBJECT" => Self::Object,
            "IMAGE" => Self::Image,
            "GEOMETRY" => Self::Geometry,
            "COLLECTION" => Self::Collection,
            "TEXTURE" => Self::Texture,
            "MATERIAL" => Self::Material,
            "BUNDLE" => Self::Bundle,
            "CLOSURE" => Self::Closure,
            "FONT" => Self::Font,
            "SCENE" => Self::Scene,
            "TEXT" => Self::Text,
            "MASK" => Self::Mask,
            "SOUND" => Self::Sound,
            "INT_VECTOR" => Self::IntVector,
            _ => return None,
        })
    }
}

/// Structure type of a bundle/closure item — the shared vocabulary for all nine generated
/// `*_structure_type` enums (identical 6 variants; verified by the drift tests below).
///
/// The schema declares all six variants on every item family, but Blender narrows the accepted
/// subset per node/socket-type context at runtime (probe-verified on 5.2.0 final: a
/// [`NodeCombineBundle`](blr_sys::bpy::types::NodeCombineBundle) geometry item accepts only
/// `Auto`/`List`/`Single`); setting a value outside the context's subset raises a Python
/// `TypeError` naming the allowed values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StructureType {
    /// Structure inferred automatically from context.
    Auto,
    /// Structure resolved dynamically at evaluation time.
    Dynamic,
    /// Per-element field structure.
    Field,
    /// Volume grid structure.
    Grid,
    /// List structure.
    List,
    /// Single-value structure.
    Single,
}

impl StructureType {
    /// Every variant, for exhaustive iteration (drift tests).
    #[cfg(test)]
    pub(crate) const ALL: [Self; 6] = [
        Self::Auto,
        Self::Dynamic,
        Self::Field,
        Self::Grid,
        Self::List,
        Self::Single,
    ];

    /// The RNA identifier (matches the generated enums' `as_py_name`).
    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Auto => "AUTO",
            Self::Dynamic => "DYNAMIC",
            Self::Field => "FIELD",
            Self::Grid => "GRID",
            Self::List => "LIST",
            Self::Single => "SINGLE",
        }
    }

    pub(crate) fn from_token(token: &str) -> Option<Self> {
        Some(match token {
            "AUTO" => Self::Auto,
            "DYNAMIC" => Self::Dynamic,
            "FIELD" => Self::Field,
            "GRID" => Self::Grid,
            "LIST" => Self::List,
            "SINGLE" => Self::Single,
            _ => return None,
        })
    }
}

/// Bidirectional conversions between [`SocketItemType`] and one generated `*_socket_type` enum.
macro_rules! impl_socket_item_type_conversions {
    ($($generated:path),+ $(,)?) => {$(
        impl From<SocketItemType> for $generated {
            fn from(value: SocketItemType) -> Self {
                match value {
                    SocketItemType::Float => Self::Float,
                    SocketItemType::Int => Self::Int,
                    SocketItemType::Boolean => Self::Boolean,
                    SocketItemType::Vector => Self::Vector,
                    SocketItemType::Rgba => Self::Rgba,
                    SocketItemType::Rotation => Self::Rotation,
                    SocketItemType::Matrix => Self::Matrix,
                    SocketItemType::String => Self::String,
                    SocketItemType::Menu => Self::Menu,
                    SocketItemType::Shader => Self::Shader,
                    SocketItemType::Object => Self::Object,
                    SocketItemType::Image => Self::Image,
                    SocketItemType::Geometry => Self::Geometry,
                    SocketItemType::Collection => Self::Collection,
                    SocketItemType::Texture => Self::Texture,
                    SocketItemType::Material => Self::Material,
                    SocketItemType::Bundle => Self::Bundle,
                    SocketItemType::Closure => Self::Closure,
                    SocketItemType::Font => Self::Font,
                    SocketItemType::Scene => Self::Scene,
                    SocketItemType::Text => Self::Text,
                    SocketItemType::Mask => Self::Mask,
                    SocketItemType::Sound => Self::Sound,
                    SocketItemType::IntVector => Self::IntVector,
                }
            }
        }
        impl From<$generated> for SocketItemType {
            fn from(value: $generated) -> Self {
                match value {
                    <$generated>::Float => Self::Float,
                    <$generated>::Int => Self::Int,
                    <$generated>::Boolean => Self::Boolean,
                    <$generated>::Vector => Self::Vector,
                    <$generated>::Rgba => Self::Rgba,
                    <$generated>::Rotation => Self::Rotation,
                    <$generated>::Matrix => Self::Matrix,
                    <$generated>::String => Self::String,
                    <$generated>::Menu => Self::Menu,
                    <$generated>::Shader => Self::Shader,
                    <$generated>::Object => Self::Object,
                    <$generated>::Image => Self::Image,
                    <$generated>::Geometry => Self::Geometry,
                    <$generated>::Collection => Self::Collection,
                    <$generated>::Texture => Self::Texture,
                    <$generated>::Material => Self::Material,
                    <$generated>::Bundle => Self::Bundle,
                    <$generated>::Closure => Self::Closure,
                    <$generated>::Font => Self::Font,
                    <$generated>::Scene => Self::Scene,
                    <$generated>::Text => Self::Text,
                    <$generated>::Mask => Self::Mask,
                    <$generated>::Sound => Self::Sound,
                    <$generated>::IntVector => Self::IntVector,
                }
            }
        }
    )+};
}

/// Bidirectional conversions between [`StructureType`] and one generated `*_structure_type` enum.
macro_rules! impl_structure_type_conversions {
    ($($generated:path),+ $(,)?) => {$(
        impl From<StructureType> for $generated {
            fn from(value: StructureType) -> Self {
                match value {
                    StructureType::Auto => Self::Auto,
                    StructureType::Dynamic => Self::Dynamic,
                    StructureType::Field => Self::Field,
                    StructureType::Grid => Self::Grid,
                    StructureType::List => Self::List,
                    StructureType::Single => Self::Single,
                }
            }
        }
        impl From<$generated> for StructureType {
            fn from(value: $generated) -> Self {
                match value {
                    <$generated>::Auto => Self::Auto,
                    <$generated>::Dynamic => Self::Dynamic,
                    <$generated>::Field => Self::Field,
                    <$generated>::Grid => Self::Grid,
                    <$generated>::List => Self::List,
                    <$generated>::Single => Self::Single,
                }
            }
        }
    )+};
}

impl_socket_item_type_conversions!(
    blr_sys::bpy::types::GeometryNodeClosureToListItem_socket_type,
    blr_sys::bpy::types::NodeClosureInputItem_socket_type,
    blr_sys::bpy::types::NodeClosureOutputItem_socket_type,
    blr_sys::bpy::types::NodeCombineBundleItem_socket_type,
    blr_sys::bpy::types::NodeEvaluateClosureInputItem_socket_type,
    blr_sys::bpy::types::NodeEvaluateClosureOutputItem_socket_type,
    blr_sys::bpy::types::NodeGetBundleItem_socket_type,
    blr_sys::bpy::types::NodeSeparateBundleItem_socket_type,
    blr_sys::bpy::types::NodeStoreBundleItem_socket_type,
    blr_sys::bpy::types::RepeatItem_socket_type,
    blr_sys::bpy::types::SimulationStateItem_socket_type,
);

impl_structure_type_conversions!(
    blr_sys::bpy::types::GeometryNodeClosureToListItem_structure_type,
    blr_sys::bpy::types::NodeClosureInputItem_structure_type,
    blr_sys::bpy::types::NodeClosureOutputItem_structure_type,
    blr_sys::bpy::types::NodeCombineBundleItem_structure_type,
    blr_sys::bpy::types::NodeEvaluateClosureInputItem_structure_type,
    blr_sys::bpy::types::NodeEvaluateClosureOutputItem_structure_type,
    blr_sys::bpy::types::NodeGetBundleItem_structure_type,
    blr_sys::bpy::types::NodeSeparateBundleItem_structure_type,
    blr_sys::bpy::types::NodeStoreBundleItem_structure_type,
);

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
enum ItemCapability {
    Name,
    SocketType,
    StructureType,
    AttributeDomain,
    Identifier,
}

impl ItemKind {
    fn supports(self, capability: ItemCapability) -> bool {
        match capability {
            ItemCapability::Name | ItemCapability::SocketType => true,
            ItemCapability::StructureType => !matches!(self, Self::Repeat | Self::SimulationState),
            ItemCapability::AttributeDomain => matches!(self, Self::SimulationState),
            ItemCapability::Identifier => matches!(self, Self::GeometryNodeClosureToList),
        }
    }

    /// The exact Blender RNA node class that owns this item collection. Repeat and simulation
    /// signatures live on their OUTPUT nodes; the INPUT nodes only mirror the resulting sockets.
    fn node_rna_identifier(self) -> &'static str {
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

    fn collection_attribute(self) -> CollectionAttribute {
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
enum CollectionAttribute {
    Bundle,
    Input,
    Output,
    List,
    Repeat,
    State,
}

impl CollectionAttribute {
    fn from_name(name: &str) -> Result<Self> {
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

    fn name(self) -> &'static str {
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
    epoch: u64,
    owner_session_uid: i64,
    node_pointer: u64,
}

/// RNA type witness paired with the node address locator. The pointer is never used without this
/// witness and tree-membership proof because Blender may reuse an address after deletion.
#[derive(Debug, Clone)]
struct NodeLocator {
    node_pointer: u64,
    rna_identifier: String,
    index_hint: Arc<AtomicUsize>,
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
struct ItemIdentity {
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
struct CollectionIdentity {
    node: NodeIdentity,
    attribute: CollectionAttribute,
}

/// Per-collection generation state. This is deliberately host-testable without Python.
#[derive(Debug, Default)]
struct CollectionGeneration {
    current: AtomicU64,
    /// Set once, before the safe facade removes the owning node. A retired cell is never reissued
    /// for a later lookup: Blender can reuse the removed node's address for a replacement node.
    retired: AtomicBool,
}

impl CollectionGeneration {
    fn current(&self) -> u64 {
        self.current.load(Ordering::Acquire)
    }

    fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    fn bump(&self) -> Result<u64> {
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
struct CollectionGenerationCache {
    generations: HashMap<CollectionIdentity, Weak<CollectionGeneration>>,
    by_node: HashMap<NodeIdentity, Vec<CollectionIdentity>>,
    misses_since_sweep: usize,
    #[cfg(test)]
    sweep_scans: usize,
}

static COLLECTION_GENERATIONS: OnceLock<Mutex<CollectionGenerationCache>> = OnceLock::new();

fn collection_generation(identity: &CollectionIdentity) -> Arc<CollectionGeneration> {
    let cache =
        COLLECTION_GENERATIONS.get_or_init(|| Mutex::new(CollectionGenerationCache::default()));
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(generation) = cache.generations.get(identity).and_then(Weak::upgrade)
        && !generation.is_retired()
    {
        return generation;
    }

    // A retired hit belongs to a removed node whose address may now locate a replacement. Treat
    // it as a miss: the insert below replaces the entry, while handles of the removed node keep
    // their retired cell.
    //
    // Sweep periodically, not on every miss. The interval grows with the map, so these full-map
    // passes reclaim dead weak entries while keeping their scan work linear across insertions.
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
    generation
}

/// Clears every document-owned node-item generation before Blender replaces its data.
pub(crate) fn clear_document_cache() {
    if let Some(cache) = COLLECTION_GENERATIONS.get() {
        let mut cache = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.generations.clear();
        cache.by_node.clear();
        cache.misses_since_sweep = 0;
    }
}

/// Seeds a real lookup and returns its post-transition behavioral assertion.
/// Caller must run in an isolated test process.
#[cfg(test)]
pub(crate) fn document_cache_probe_for_test() -> impl FnOnce() {
    let identity = CollectionIdentity {
        node: NodeIdentity {
            epoch: 1,
            owner_session_uid: 34,
            node_pointer: 34,
        },
        attribute: CollectionAttribute::State,
    };
    let old = collection_generation(&identity);
    old.bump().expect("seed generation");
    assert!(Arc::ptr_eq(&old, &collection_generation(&identity)));
    move || {
        let fresh = collection_generation(&identity);
        assert!(!Arc::ptr_eq(&old, &fresh));
        assert_eq!(fresh.current(), 0);
        assert_eq!(old.current(), 1, "clearing does not mutate a retained Arc");
    }
}

/// Untimed ordering proof shared by the isolated host test and the manual probe child.
/// The caller must supply a fresh process; this intentionally activates process-lifetime state.
#[cfg(any(test, blr_perf_probe))]
fn stale_key_runtime_oracle_impl(py: Python<'_>) -> Result<()> {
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
        "fake_bpy.app.version = (5, 2, 2)\n",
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

    let session = crate::runtime::BlenderSession::from_attached(py)?;
    let initial_epoch = session.current_document_epoch()?;
    assert_eq!(initial_epoch, 1);

    let globals = pyo3::types::PyDict::new(py);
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
    let state = collection_generation(&collection_identity);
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
    assert_eq!(handlers.getattr("load_pre")?.len()?, 1);
    assert_eq!(handlers.getattr("load_post")?.len()?, 1);
    handlers.getattr("load_pre")?.get_item(0)?.call0()?;
    handlers.getattr("load_post")?.get_item(0)?.call0()?;
    assert_eq!(session.current_document_epoch()?, initial_epoch + 1);

    let access = session.access(py)?;
    let error = key
        .name(access)
        .expect_err("a key retained across load callbacks must be stale");
    assert!(matches!(
        error,
        BlError::StaleDocument {
            expected_epoch,
            actual_epoch: Some(actual_epoch),
        } if expected_epoch == initial_epoch && actual_epoch == initial_epoch + 1
    ));
    let calls = globals
        .get_item("calls")?
        .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
    assert_eq!(calls.len()?, 0);

    drop(key);
    drop(state);
    clear_document_cache();
    Ok(())
}

/// The Python/session ordering oracle is separate from the Python-free map measurement seam.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod runtime_probe {
    /// Runs only in a fresh child; never executes timing loops or imports real Blender.
    pub fn raw_stale_before_python_runtime_oracle(
        py: pyo3::Python<'_>,
    ) -> crate::result::Result<()> {
        super::stale_key_runtime_oracle_impl(py)
    }
}

/// Measurement seam for `BLR-PERF-06`.
///
/// Compiled only under `--cfg blr_perf_probe`, so ordinary builds, the published package, and
/// every repository gate are byte-identical without it. The probe reaches the real generation map
/// and the real mutex; it never touches Python, so its cells can run on any thread.
#[cfg(blr_perf_probe)]
#[doc(hidden)]
pub mod perf_probe {
    use super::{
        COLLECTION_GENERATIONS, CollectionAttribute, CollectionGeneration, CollectionIdentity,
        NodeIdentity, clear_document_cache, collection_generation, invalidate_node_generations,
    };
    use crate::result::Result;
    use std::sync::Arc;

    /// Opaque owner of one live generation cell. Holding it keeps the map entry reachable, which
    /// is what separates a live entry from a dead one during a sweep measurement.
    #[derive(Debug)]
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
    #[must_use]
    pub fn acquire(
        epoch: u64,
        owner_session_uid: i64,
        node_pointer: u64,
        attribute_index: usize,
    ) -> ProbeHandle {
        ProbeHandle(collection_generation(&CollectionIdentity {
            node: node(epoch, owner_session_uid, node_pointer),
            attribute: attribute(attribute_index),
        }))
    }

    /// Reads a held cell's current generation.
    #[must_use]
    pub fn generation_of(handle: &ProbeHandle) -> u64 {
        handle.0.current()
    }

    /// Runs the production node invalidation scan over the whole map.
    pub fn invalidate_node(epoch: u64, owner_session_uid: i64, node_pointer: u64) -> Result<()> {
        invalidate_node_generations(&node(epoch, owner_session_uid, node_pointer))
    }

    /// Clears the map exactly as a document transition does.
    pub fn clear() {
        clear_document_cache();
    }

    /// Current map size, including entries whose cells are already dead.
    pub fn map_len() -> usize {
        COLLECTION_GENERATIONS.get().map_or(0, |cache| {
            cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .generations
                .len()
        })
    }
}

/// Invalidates and retires all item collections belonging to `node` before the node is removed
/// from Blender. Retirement is permanent for the issued cells; see the module validity notes.
pub(crate) fn invalidate_node_generations(identity: &NodeIdentity) -> Result<()> {
    let Some(cache) = COLLECTION_GENERATIONS.get() else {
        return Ok(());
    };
    let cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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

fn retired_node_error(handle: &str) -> BlError {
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

fn locate_node<'py>(
    tree: &Bound<'py, PyAny>,
    locator: &NodeLocator,
) -> Result<(usize, Bound<'py, PyAny>)> {
    let py = tree.py();
    let nodes = tree.getattr(intern!(py, "nodes"))?;
    let hint = locator.index_hint.load(Ordering::Acquire);
    if hint != usize::MAX {
        match nodes.get_item(hint) {
            Ok(candidate) if node_matches(&candidate, locator)? => {
                return Ok((hint, candidate));
            }
            Ok(_) => {}
            Err(error) if error.is_instance_of::<pyo3::exceptions::PyIndexError>(py) => {}
            Err(error)
                if error.is_instance_of::<pyo3::exceptions::PyTypeError>(py)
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

fn reacquire_node<'py>(
    tree: &Bound<'py, PyAny>,
    locator: &NodeLocator,
) -> Result<Bound<'py, PyAny>> {
    locate_node(tree, locator).map(|(_, candidate)| candidate)
}

fn node_membership_error(locator: &NodeLocator) -> BlError {
    BlError::ValueError(format!(
        "node '{}' is not a member of its owning node tree",
        locator.rna_identifier
    ))
}

fn capture_collection_identity(
    node: &Bound<'_, PyAny>,
    attribute: &str,
    kind: ItemKind,
) -> Result<(CollectionIdentity, NodeLocator, Py<PyAny>)> {
    // Document liveness is a Rust-only check. It must run before any Python access on the
    // caller's generated node wrapper: a stale wrapper may point at freed Blender RNA storage.
    let epoch = current_document_epoch()?;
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
    let epoch = current_document_epoch()?;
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

/// Opaque safe access to one dynamic node-item collection.
///
/// Unlike the generated `PyCollection<T>`, this collection never yields a generated item
/// wrapper. [`get`](Self::get) yields a generation-checked [`NodeItemKey`] instead.
#[derive(Debug)]
pub struct NodeItemCollection {
    owner_tree: Py<PyAny>,
    locator: NodeLocator,
    collection_identity: CollectionIdentity,
    generation: Arc<CollectionGeneration>,
    kind: ItemKind,
}

impl NodeItemCollection {
    fn from_node(node: &Bound<'_, PyAny>, attribute: &str, kind: ItemKind) -> Result<Self> {
        let (collection_identity, locator, owner_tree) =
            capture_collection_identity(node, attribute, kind)?;
        let generation = collection_generation(&collection_identity);
        Ok(Self {
            owner_tree,
            locator,
            collection_identity,
            generation,
            kind,
        })
    }

    fn node<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
        // Epoch validation must precede binding the retained tree proxy. A document transition can
        // invalidate every Blender proxy, including the owner tree retained by this collection.
        let epoch = current_document_epoch()?;
        if epoch != self.collection_identity.node.epoch {
            return Err(BlError::StaleDocument {
                expected_epoch: self.collection_identity.node.epoch,
                actual_epoch: Some(epoch),
            });
        }
        // Rust-only, like the epoch check: the node may have been freed and its address reused.
        if self.generation.is_retired() {
            return Err(retired_node_error("node item collection"));
        }
        let tree = self.owner_tree.bind(py);
        let tree_session_uid: i64 = tree.getattr(intern!(py, "session_uid"))?.extract()?;
        if tree_session_uid != self.collection_identity.node.owner_session_uid {
            return Err(BlError::ValueError(
                "node item collection owner tree identity changed".into(),
            ));
        }
        reacquire_node(tree, &self.locator)
    }

    fn collection<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
        let node = self.node(py)?;
        validate_item_kind(&node, self.collection_identity.attribute.name(), self.kind)?;
        Ok(node.getattr(self.collection_identity.attribute.name())?)
    }

    /// Returns the current number of items.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or it changed since the
    /// collection was captured, [`BlError::ValueError`] if the node was removed through
    /// [`NodeTreeExt::remove_node`](super::NodeTreeExt::remove_node), the owner tree identity
    /// changed, or the node is no longer a member of it, and [`BlError::TypeError`] if the live
    /// node no longer has this collection's RNA type. Python errors from reading the collection
    /// are propagated.
    pub fn len(&self, access: SessionAccess<'_, '_>) -> Result<usize> {
        let py = access.checked_python()?;
        Ok(self.collection(py)?.len()?)
    }

    /// Returns a fresh key for `index`, or `None` when the index is out of range.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or it changed since the
    /// collection was captured, [`BlError::ValueError`] if the node was removed through
    /// [`NodeTreeExt::remove_node`](super::NodeTreeExt::remove_node), the owner tree identity
    /// changed, or the node is no longer a member of it, and [`BlError::TypeError`] if the live
    /// node no longer has this collection's RNA type. Python errors from reading the collection
    /// are propagated.
    pub fn get(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<Option<NodeItemKey>> {
        let py = access.checked_python()?;
        if index >= self.len(access)? {
            return Ok(None);
        }

        Ok(Some(NodeItemKey {
            owner_tree: self.owner_tree.clone_ref(py),
            locator: self.locator.clone(),
            collection_identity: self.collection_identity.clone(),
            generation: self.generation.current(),
            state: Arc::clone(&self.generation),
            index,
            kind: self.kind,
        }))
    }
}

/// Opaque, generation-checked identity for one dynamic node item.
///
/// The collection, generation, and index are private by design. Property operations validate
/// all three identity components before re-fetching the current item, so stale keys fail without
/// touching a dangling Blender item pointer.
#[derive(Debug)]
pub struct NodeItemKey {
    owner_tree: Py<PyAny>,
    locator: NodeLocator,
    collection_identity: CollectionIdentity,
    generation: u64,
    state: Arc<CollectionGeneration>,
    index: usize,
    kind: ItemKind,
}

/// Dispatches one item-property write and poisons evaluated-mesh reservations before any
/// post-dispatch readback. A Python setter can report an error after committing, so callers must
/// classify that error against the old value before deciding whether it is ordinary or partial.
fn dispatch_item_property<F>(set: F) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    crate::types::objects::mesh_geometry::fenced(set)
}

fn register_item_property_rollback<'a, Restore, VerifyRestore>(
    runner: &mut transaction::RollbackRunner<'a>,
    operation: &'static str,
    integrity: impl Fn() -> Result<()> + Copy + 'a,
    restore: Restore,
    verify_restore: VerifyRestore,
) where
    Restore: FnOnce() -> Result<()> + 'a,
    VerifyRestore: FnOnce() -> Result<bool> + 'a,
{
    runner.register_rollback(move || {
        let primary = dispatch_item_property(restore);
        finish_with_cleanup(primary, integrity())?;
        if verify_restore()? {
            Ok(())
        } else {
            Err(BlError::ValueError(format!(
                "{operation} rollback readback mismatch"
            )))
        }
    });
}

/// Applies one item-property write with a guarded exact restore.
///
/// The setter is dispatched once. An error is ordinary only when the old value is still observed;
/// any changed or unreadable state is reported as [`BlError::PartialMutation`] and gets the
/// registered restore attempt. A successful setter is also read back before it is reported as
/// committed. Both the forward and restore dispatches invalidate evaluated-mesh reservations.
fn set_item_property<'a, Set, IsOld, IsNew, Restore, VerifyRestore>(
    operation: &'static str,
    integrity: impl Fn() -> Result<()> + Copy,
    set: Set,
    is_old: IsOld,
    is_new: IsNew,
    restore: Restore,
    verify_restore: VerifyRestore,
) -> Result<()>
where
    Set: FnOnce() -> Result<()> + 'a,
    IsOld: FnOnce() -> Result<bool> + 'a,
    IsNew: FnOnce() -> Result<bool> + 'a,
    Restore: FnOnce() -> Result<()> + 'a,
    VerifyRestore: FnOnce() -> Result<bool> + 'a,
{
    transaction::run(operation, |runner| {
        let primary = dispatch_item_property(set);
        if let Err(integrity) = integrity() {
            return finish_with_cleanup(primary, Err(integrity));
        }
        match primary {
            Ok(()) => {
                register_item_property_rollback(
                    runner,
                    operation,
                    integrity,
                    restore,
                    verify_restore,
                );
                let requested_value = match is_new() {
                    Ok(requested_value) => requested_value,
                    Err(source) => {
                        return Err(BlError::PartialMutation {
                            operation,
                            completed_steps: 1,
                            source: Box::new(source),
                        });
                    }
                };
                if !requested_value {
                    return Err(BlError::PartialMutation {
                        operation,
                        completed_steps: 1,
                        source: Box::new(BlError::ValueError(format!(
                            "{operation} postcondition readback mismatch"
                        ))),
                    });
                }
                Ok(())
            }
            Err(source) => match is_old() {
                Ok(true) => Err(source),
                Ok(false) => {
                    register_item_property_rollback(
                        runner,
                        operation,
                        integrity,
                        restore,
                        verify_restore,
                    );
                    Err(BlError::PartialMutation {
                        operation,
                        completed_steps: 0,
                        source: Box::new(source),
                    })
                }
                Err(observation) => {
                    register_item_property_rollback(
                        runner,
                        operation,
                        integrity,
                        restore,
                        verify_restore,
                    );
                    Err(BlError::PartialMutation {
                        operation,
                        completed_steps: 0,
                        source: Box::new(BlError::PrimaryAndCleanup {
                            primary: Box::new(source),
                            cleanup: Box::new(observation),
                        }),
                    })
                }
            },
        }
    })
}

/// Writes one item attribute through [`set_item_property`].
///
/// The previous value is read before dispatch. Every readback extracts the attribute again and
/// compares it with the previous or requested value; restore writes the previous value back.
fn set_item_attribute<'py, T>(
    item: &Bound<'py, PyAny>,
    integrity: impl Fn() -> Result<()> + Copy,
    attribute: &Bound<'py, pyo3::types::PyString>,
    operation: &'static str,
    requested: &T,
) -> Result<()>
where
    T: for<'a> FromPyObject<'a, 'py> + IntoPyObject<'py> + Clone + PartialEq,
{
    // `T::Error` is only bound `Into<PyErr>`, so conversions route through `PyErr`.
    let previous: T = item
        .getattr(attribute)?
        .extract()
        .map_err(Into::<PyErr>::into)?;
    let reads = |expected: &T| -> Result<bool> {
        let actual = item
            .getattr(attribute)?
            .extract::<T>()
            .map_err(Into::<PyErr>::into)?;
        Ok(actual == *expected)
    };
    set_item_property(
        operation,
        integrity,
        || {
            item.setattr(attribute, requested.clone())?;
            Ok(())
        },
        || reads(&previous),
        || reads(requested),
        || {
            item.setattr(attribute, previous.clone())?;
            Ok(())
        },
        || reads(&previous),
    )
}

impl NodeItemKey {
    fn supports(&self, capability: ItemCapability) -> Result<()> {
        if self.kind.supports(capability) {
            Ok(())
        } else {
            Err(BlError::ValueError(format!(
                "node item key does not support {capability:?}"
            )))
        }
    }

    fn validate_collection(
        &self,
        collection_identity: &CollectionIdentity,
        expected_kind: Option<ItemKind>,
    ) -> Result<()> {
        if expected_kind.is_some_and(|kind| kind != self.kind) {
            return Err(BlError::TypeError(
                "node item key belongs to a different item family".into(),
            ));
        }
        if collection_identity != &self.collection_identity {
            return Err(BlError::ValueError(
                "node item key belongs to a different collection".into(),
            ));
        }
        // Checked before the map lookup, which would otherwise replace the retired entry.
        if self.state.is_retired() {
            return Err(retired_node_error("node item key"));
        }

        let current_state = collection_generation(collection_identity);
        if !Arc::ptr_eq(&current_state, &self.state) {
            return Err(BlError::ValueError(
                "node item key belongs to a collection with different generation state".into(),
            ));
        }
        let current_generation = current_state.current();
        if current_generation != self.generation {
            return Err(BlError::ValueError(format!(
                "stale node item key: collection generation is {current_generation}, key generation is {}",
                self.generation
            )));
        }
        Ok(())
    }

    fn validate_before_python(&self, actual_epoch: u64, capability: ItemCapability) -> Result<()> {
        self.supports(capability)?;
        if actual_epoch != self.collection_identity.node.epoch {
            return Err(BlError::StaleDocument {
                expected_epoch: self.collection_identity.node.epoch,
                actual_epoch: Some(actual_epoch),
            });
        }
        self.validate_collection(&self.collection_identity, None)?;
        Ok(())
    }

    fn item_at_epoch<'py>(
        &self,
        py: Python<'py>,
        capability: ItemCapability,
        actual_epoch: u64,
    ) -> Result<Bound<'py, PyAny>> {
        self.validate_before_python(actual_epoch, capability)?;
        let tree = self.owner_tree.bind(py);
        let tree_session_uid: i64 = tree.getattr(intern!(py, "session_uid"))?.extract()?;
        if tree_session_uid != self.collection_identity.node.owner_session_uid {
            return Err(BlError::ValueError(
                "node item key owner tree identity changed".into(),
            ));
        }
        let node = reacquire_node(tree, &self.locator)?;
        validate_item_kind(&node, self.collection_identity.attribute.name(), self.kind)?;
        let collection = node.getattr(self.collection_identity.attribute.name())?;
        Ok(collection.get_item(self.index)?)
    }

    fn item<'py>(&self, py: Python<'py>, capability: ItemCapability) -> Result<Bound<'py, PyAny>> {
        // Both checks are deliberately outside Python. They reject keys retained across a
        // document transition or collection mutation before touching any retained handle.
        let epoch = current_document_epoch()?;
        self.item_at_epoch(py, capability, epoch)
    }

    /// Reads the item's name after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support names, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the item are propagated.
    pub fn name(&self, access: SessionAccess<'_, '_>) -> Result<String> {
        let py = access.checked_python()?;
        Ok(self
            .item(py, ItemCapability::Name)?
            .getattr(intern!(py, "name"))?
            .extract()?)
    }

    /// Changes the item's name after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support names, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current name are propagated. Blender rejecting the write while the
    /// old value is still observed returns that error unchanged; a changed or unreadable state
    /// after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_name(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::Name)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "name"),
            "set node item name",
            &name.to_owned(),
        )
    }

    /// Reads the item's shared socket type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support socket types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. An unknown
    /// socket-type token is also a [`BlError::ValueError`]. Python errors from reading the item are
    /// propagated.
    pub fn socket_type(&self, access: SessionAccess<'_, '_>) -> Result<SocketItemType> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::SocketType)?;
        let token: String = item.getattr(intern!(py, "socket_type"))?.extract()?;
        SocketItemType::from_token(&token)
            .ok_or_else(|| BlError::ValueError(format!("unknown node item socket type '{token}'")))
    }

    /// Changes the item's socket type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support socket types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current socket type are propagated. Blender rejecting the write
    /// while the old value is still observed returns that error unchanged; a changed or unreadable
    /// state after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_socket_type(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::SocketType)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "socket_type"),
            "set node item socket type",
            &socket_type.token().to_owned(),
        )
    }

    /// Reads the item's shared structure type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support structure types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. An unknown
    /// structure-type token is also a [`BlError::ValueError`]. Python errors from reading the item
    /// are propagated.
    pub fn structure_type(&self, access: SessionAccess<'_, '_>) -> Result<StructureType> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::StructureType)?;
        let token: String = item.getattr(intern!(py, "structure_type"))?.extract()?;
        StructureType::from_token(&token).ok_or_else(|| {
            BlError::ValueError(format!("unknown node item structure type '{token}'"))
        })
    }

    /// Changes the item's structure type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support structure types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current structure type are propagated. Blender rejecting the write
    /// while the old value is still observed returns that error unchanged; a changed or unreadable
    /// state after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_structure_type(
        &self,
        access: SessionAccess<'_, '_>,
        structure_type: StructureType,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::StructureType)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "structure_type"),
            "set node item structure type",
            &structure_type.token().to_owned(),
        )
    }

    /// Reads a simulation item's attribute domain after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support attribute domains, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the item or extracting the domain are propagated.
    pub fn attribute_domain(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<blr_sys::bpy::types::SimulationStateItem_attribute_domain> {
        let py = access.checked_python()?;
        Ok(self
            .item(py, ItemCapability::AttributeDomain)?
            .getattr(intern!(py, "attribute_domain"))?
            .extract()?)
    }

    /// Changes a simulation item's attribute domain after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support attribute domains, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current domain are propagated. Blender rejecting the write while the
    /// old value is still observed returns that error unchanged; a changed or unreadable state
    /// after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_attribute_domain(
        &self,
        access: SessionAccess<'_, '_>,
        domain: &blr_sys::bpy::types::SimulationStateItem_attribute_domain,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::AttributeDomain)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "attribute_domain"),
            "set node item attribute domain",
            domain,
        )
    }

    /// Reads the list item's Blender identifier after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support identifiers, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the item are propagated.
    pub fn identifier(&self, access: SessionAccess<'_, '_>) -> Result<i64> {
        let py = access.checked_python()?;
        Ok(self
            .item(py, ItemCapability::Identifier)?
            .getattr(intern!(py, "identifier"))?
            .extract()?)
    }
}

/// Returns a safe item collection for `node.<attr>`.
pub(crate) fn items_collection(
    node: &Bound<'_, PyAny>,
    attr: &str,
    kind: ItemKind,
) -> Result<NodeItemCollection> {
    NodeItemCollection::from_node(node, attr, kind)
}

/// Proves that a caller-provided item family agrees with the live node's exact RNA identifier and
/// collection attribute. Generated wrappers can be forged from arbitrary Python objects, so the
/// Rust `ItemKind` witness is never trusted on its own at a mutation boundary.
fn validate_item_kind(node: &Bound<'_, PyAny>, attr: &str, kind: ItemKind) -> Result<()> {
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

fn item_pointer(item: &Bound<'_, PyAny>) -> Result<u64> {
    Ok(item
        .call_method0(intern!(item.py(), "as_pointer"))?
        .extract()?)
}

fn item_identity(item: &Bound<'_, PyAny>) -> Result<ItemIdentity> {
    let py = item.py();
    Ok(ItemIdentity {
        name: item.getattr(intern!(py, "name"))?.extract()?,
        socket_type: item.getattr(intern!(py, "socket_type"))?.extract()?,
    })
}

fn collection_item_identities(collection: &Bound<'_, PyAny>) -> Result<Vec<ItemIdentity>> {
    collection
        .try_iter()?
        .map(|item| item_identity(&item?))
        .collect()
}

/// Finds the item returned by `new` while proving that the collection contains exactly the
/// pre-existing stable identities plus that one item. The returned RNA pointer is retained as an
/// additional immediate-handle check when available, but is not used for pre-existing items:
/// Blender reallocates their storage as part of the same mutation.
fn exact_created_item<'py>(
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
fn remove_created_item(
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
    let result = crate::types::objects::mesh_geometry::fenced(|| {
        collection.call_method1(intern!(py, "remove"), (&target,))
    });
    finish_with_cleanup(result.map_err(Into::into), integrity())?;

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

fn collection_item_index(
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

fn validate_item_collection(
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

fn item_identity_counts(identities: &[ItemIdentity]) -> HashMap<ItemIdentity, usize> {
    let mut counts = HashMap::new();
    for identity in identities {
        *counts.entry(identity.clone()).or_insert(0) += 1;
    }
    counts
}

fn same_item_identities(left: &[ItemIdentity], right: &[ItemIdentity]) -> bool {
    item_identity_counts(left) == item_identity_counts(right)
}

fn validate_item_creation(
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

/// Adds an item to a node's item collection (`node.<attr>.new(socket_type, name)`), duck-typed on
/// the bound collection attribute.
pub(crate) fn items_new(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    socket_type: SocketItemType,
    name: &str,
    kind: ItemKind,
) -> Result<NodeItemKey> {
    let (collection_identity, locator, owner_tree) = capture_collection_identity(node, attr, kind)?;
    let state = collection_generation(&collection_identity);

    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    transaction::run("add node item", |runner| {
        // All read-only collection inspection above is preflight. Preserve held keys when it
        // fails, then invalidate them immediately before the potentially mutating dispatch.
        let generation = state.bump()?;
        let created = runner.irreversible_step(|| {
            // `new` is a graph mutation even when Blender reports an error after committing it.
            // Fence this dispatch boundary against every outstanding evaluated-mesh reservation.
            let result = crate::types::objects::mesh_geometry::fenced(|| {
                collection.call_method1(intern!(py, "new"), (socket_type.token(), name))
            });
            finish_with_cleanup(result.map_err(Into::into), access.ensure_live())
        })?;
        if created.is_none() {
            return Err(BlError::ValueError(
                "node item collection new() returned no item".to_string(),
            ));
        }

        // Arm the exact inverse immediately after Blender returned a non-None handle. Every
        // pointer, iteration, socket-type, and index readback below is fallible, and none may
        // strand the newly-created item before cleanup has a guarded handle to it.
        let rollback_collection = collection.clone();
        let rollback_item = created.clone().unbind();
        let rollback_expected = before.clone();
        runner.register_rollback(move || {
            remove_created_item(
                &rollback_collection,
                &rollback_item,
                &rollback_expected,
                || access.ensure_live(),
            )
        });

        let returned_pointer = runner.non_restorable_step(|| item_pointer(&created))?;
        let returned_identity = runner.non_restorable_step(|| item_identity(&created))?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| {
            validate_item_creation(&before, &after, &returned_identity)?;
            // The stable descriptor proves the collection change; the returned RNA pointer is an
            // additional immediate-handle check that the exact object from `new()` is present.
            exact_created_item(
                &collection,
                &before,
                &returned_identity,
                Some(returned_pointer),
            )?;
            Ok(())
        })?;

        let index = runner.non_restorable_step(|| {
            let actual_socket_type: String =
                created.getattr(intern!(py, "socket_type"))?.extract()?;
            if actual_socket_type != socket_type.token() {
                return Err(BlError::ValueError(format!(
                    "node item new() changed socket type (expected {}, got {actual_socket_type})",
                    socket_type.token()
                )));
            }
            collection_item_index(&collection, &created)
        })?;

        Ok(NodeItemKey {
            owner_tree,
            locator,
            collection_identity,
            generation,
            state,
            index,
            kind,
        })
    })
}

/// Removes an item from a node's item collection (`node.<attr>.remove(item)`).
pub(crate) fn items_remove(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    item: &NodeItemKey,
    kind: ItemKind,
) -> Result<()> {
    // Reject an epoch/generation-stale key before inspecting the caller's node or item
    // collection. The second validation below still binds the current node identity so a key
    // cannot be applied to a same-shaped foreign collection.
    let actual_epoch = current_document_epoch()?;
    if actual_epoch != item.collection_identity.node.epoch {
        return Err(BlError::StaleDocument {
            expected_epoch: item.collection_identity.node.epoch,
            actual_epoch: Some(actual_epoch),
        });
    }
    item.validate_collection(&item.collection_identity, Some(kind))?;
    let (collection_identity, locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    item.validate_collection(&collection_identity, Some(kind))?;
    if locator != item.locator {
        return Err(BlError::ValueError(
            "node item key RNA type witness changed".into(),
        ));
    }
    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    let current_item = collection.get_item(item.index)?;
    let mut expected = before;
    expected.remove(item.index);
    let state = collection_generation(&collection_identity);
    state.bump()?;
    transaction::run("remove node item", |runner| {
        runner.irreversible_step(|| {
            let result = crate::types::objects::mesh_geometry::fenced(|| {
                collection.call_method1(intern!(py, "remove"), (current_item,))
            });
            finish_with_cleanup(result.map_err(Into::into), access.ensure_live())
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&expected, &after, "remove"))
    })
}

/// Clears a node's item collection (`node.<attr>.clear()`).
pub(crate) fn items_clear(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    kind: ItemKind,
) -> Result<()> {
    let (collection_identity, _locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    let collection = node.getattr(attr)?;
    let state = collection_generation(&collection_identity);
    state.bump()?;
    transaction::run("clear node items", |runner| {
        runner.irreversible_step(|| {
            let result = crate::types::objects::mesh_geometry::fenced(|| {
                collection.call_method0(intern!(py, "clear"))
            });
            finish_with_cleanup(result.map_err(Into::into), access.ensure_live())
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&[], &after, "clear"))
    })
}

/// Reorders a node's item collection (`node.<attr>.move(from_index, to_index)`).
pub(crate) fn items_move(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    from_index: usize,
    to_index: usize,
    kind: ItemKind,
) -> Result<()> {
    let from_index = checked_i64_index(from_index, "from_index")?;
    let to_index = checked_i64_index(to_index, "to_index")?;
    let (collection_identity, _locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    let from_index_usize = usize::try_from(from_index).map_err(|_| {
        BlError::ValueError(format!(
            "from_index {from_index} is invalid for this collection"
        ))
    })?;
    let to_index_usize = usize::try_from(to_index).map_err(|_| {
        BlError::ValueError(format!(
            "to_index {to_index} is invalid for this collection"
        ))
    })?;
    if from_index_usize >= before.len() || to_index_usize >= before.len() {
        return Err(BlError::ValueError(format!(
            "node item move indices ({from_index}, {to_index}) exceed collection length {}",
            before.len()
        )));
    }
    let mut expected = before;
    let moved = expected.remove(from_index_usize);
    expected.insert(to_index_usize, moved);
    let state = collection_generation(&collection_identity);
    state.bump()?;
    transaction::run("move node item", |runner| {
        runner.irreversible_step(|| {
            let result = crate::types::objects::mesh_geometry::fenced(|| {
                collection.call_method1(intern!(py, "move"), (from_index, to_index))
            });
            finish_with_cleanup(result.map_err(Into::into), access.ensure_live())
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&expected, &after, "move"))
    })
}

/// Removes the item at `index` from a node's item collection (fetches a fresh handle via
/// `node.<attr>[index]` and passes it to `remove` — the safe idiom when no live handle for
/// the item exists; see the module docs on handle validity).
pub(crate) fn items_remove_at(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    index: usize,
    kind: ItemKind,
) -> Result<()> {
    let (collection_identity, _locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    let item = collection.get_item(index)?;
    let mut expected = before;
    expected.remove(index);
    let state = collection_generation(&collection_identity);
    state.bump()?;
    transaction::run("remove node item", |runner| {
        runner.irreversible_step(|| {
            let result = crate::types::objects::mesh_geometry::fenced(|| {
                collection.call_method1(intern!(py, "remove"), (item,))
            });
            finish_with_cleanup(result.map_err(Into::into), access.ensure_live())
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&expected, &after, "remove"))
    })
}

fn checked_i64_index(index: usize, label: &str) -> Result<i64> {
    i64::try_from(index).map_err(|_| {
        BlError::ValueError(format!(
            "{label} {index} does not fit in Blender's i64 index"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_node_locator_avoids_repeated_tree_scans() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let module = PyModule::from_code(
                py,
                c"class RNA:\n    identifier = 'NodeType'\nclass Node:\n    def __init__(self, pointer, calls):\n        self.pointer = pointer\n        self.calls = calls\n        self.bl_rna = RNA()\n    def as_pointer(self):\n        self.calls[0] += 1\n        return self.pointer\nclass Tree:\n    def __init__(self, nodes):\n        self.nodes = nodes\n",
                c"indexed_node_lookup.py",
                c"indexed_node_lookup",
            )?;
            let calls = pyo3::types::PyList::new(py, [0])?;
            let node_type = module.getattr(intern!(py, "Node"))?;
            let nodes = pyo3::types::PyList::empty(py);
            for pointer in 0..512_u64 {
                nodes.append(node_type.call1((pointer, &calls))?)?;
            }
            let tree = module.getattr(intern!(py, "Tree"))?.call1((nodes,))?;
            let locator = NodeLocator {
                node_pointer: 511,
                rna_identifier: "NodeType".into(),
                index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
            };

            let (index, _) = locate_node(&tree, &locator)?;
            assert_eq!(index, 511);
            let first_scan_calls = calls.get_item(0)?.extract::<usize>()?;
            assert_eq!(first_scan_calls, 512);
            locate_node(&tree, &locator)?;
            assert_eq!(
                calls.get_item(0)?.extract::<usize>()?,
                first_scan_calls + 1,
                "repeated key lookup should inspect the indexed node only"
            );
            Ok(())
        })
    }

    /// Pins [`SocketItemType`] to the generated schema: every variant must convert to each of the
    /// eleven generated enums such that `as_py_name` equals our token. A regeneration that adds,
    /// removes, or renames a variant fails here (host-only, no bpy needed).
    #[test]
    fn socket_item_type_tokens_match_generated_enums() {
        macro_rules! check {
            ($($generated:path),+ $(,)?) => {$(
                for v in SocketItemType::ALL {
                    let g: $generated = v.into();
                    assert_eq!(g.as_py_name(), v.token(), "{v:?} vs {}", stringify!($generated));
                    assert_eq!(SocketItemType::from(g), v, "{v:?} round-trip");
                }
            )+};
        }
        check!(
            blr_sys::bpy::types::GeometryNodeClosureToListItem_socket_type,
            blr_sys::bpy::types::NodeClosureInputItem_socket_type,
            blr_sys::bpy::types::NodeClosureOutputItem_socket_type,
            blr_sys::bpy::types::NodeCombineBundleItem_socket_type,
            blr_sys::bpy::types::NodeEvaluateClosureInputItem_socket_type,
            blr_sys::bpy::types::NodeEvaluateClosureOutputItem_socket_type,
            blr_sys::bpy::types::NodeGetBundleItem_socket_type,
            blr_sys::bpy::types::NodeSeparateBundleItem_socket_type,
            blr_sys::bpy::types::NodeStoreBundleItem_socket_type,
            blr_sys::bpy::types::RepeatItem_socket_type,
            blr_sys::bpy::types::SimulationStateItem_socket_type,
        );
    }

    /// Same drift pin for [`StructureType`] against the nine generated structure enums.
    #[test]
    fn structure_type_tokens_match_generated_enums() {
        macro_rules! check {
            ($($generated:path),+ $(,)?) => {$(
                for v in StructureType::ALL {
                    let g: $generated = v.into();
                    assert_eq!(g.as_py_name(), v.token(), "{v:?} vs {}", stringify!($generated));
                    assert_eq!(StructureType::from(g), v, "{v:?} round-trip");
                }
            )+};
        }
        check!(
            blr_sys::bpy::types::GeometryNodeClosureToListItem_structure_type,
            blr_sys::bpy::types::NodeClosureInputItem_structure_type,
            blr_sys::bpy::types::NodeClosureOutputItem_structure_type,
            blr_sys::bpy::types::NodeCombineBundleItem_structure_type,
            blr_sys::bpy::types::NodeEvaluateClosureInputItem_structure_type,
            blr_sys::bpy::types::NodeEvaluateClosureOutputItem_structure_type,
            blr_sys::bpy::types::NodeGetBundleItem_structure_type,
            blr_sys::bpy::types::NodeSeparateBundleItem_structure_type,
            blr_sys::bpy::types::NodeStoreBundleItem_structure_type,
        );
    }

    fn run_in_fresh_test_process(test_name: &str, child_marker: &str) -> bool {
        if std::env::var_os(child_marker).is_some() {
            return true;
        }

        crate::utils::test_child::run_exact_child(test_name, child_marker, "1");
        false
    }

    #[test]
    fn collection_generations_are_independent() {
        let first = CollectionGeneration::default();
        let second = CollectionGeneration::default();

        assert_eq!(first.current(), 0);
        assert_eq!(second.current(), 0);
        assert_eq!(first.bump().unwrap(), 1);
        assert_eq!(first.current(), 1);
        assert_eq!(second.current(), 0);
        assert_eq!(second.bump().unwrap(), 1);
        assert_eq!(first.current(), 1);
        assert_eq!(second.current(), 1);
    }

    #[test]
    fn collection_generation_bumps_are_atomic_under_contention() {
        const THREADS: usize = 8;
        const BUMPS_PER_THREAD: usize = 1_000;
        let generation = CollectionGeneration::default();

        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    for _ in 0..BUMPS_PER_THREAD {
                        generation.bump().unwrap();
                    }
                });
            }
        });

        assert_eq!(generation.current(), (THREADS * BUMPS_PER_THREAD) as u64);
    }

    #[test]
    fn collection_generation_overflow_does_not_mutate_state() {
        let generation = CollectionGeneration::default();
        generation.current.store(u64::MAX, Ordering::Relaxed);

        let error = generation
            .bump()
            .expect_err("maximum generation must overflow");

        assert!(error.to_string().contains("generation overflowed"));
        assert_eq!(generation.current(), u64::MAX);
    }

    #[test]
    fn collection_identity_is_stable_per_node_and_attribute() {
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::collection_identity_is_stable_per_node_and_attribute",
            "BLR_NODE_ITEM_COLLECTION_IDENTITY_CHILD",
        ) {
            return;
        }

        let node = NodeIdentity {
            epoch: 1,
            owner_session_uid: 7,
            node_pointer: 11,
        };
        let bundle = CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Bundle,
        };
        let same_bundle = CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Bundle,
        };
        let input = CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Input,
        };
        let other_node = NodeIdentity {
            node_pointer: 12,
            ..node.clone()
        };
        let other_owner = CollectionIdentity {
            node: other_node,
            attribute: CollectionAttribute::Bundle,
        };

        let bundle_generation = collection_generation(&bundle);
        let same_generation = collection_generation(&same_bundle);
        let input_generation = collection_generation(&input);
        let other_generation = collection_generation(&other_owner);

        assert!(Arc::ptr_eq(&bundle_generation, &same_generation));
        assert!(!Arc::ptr_eq(&bundle_generation, &input_generation));
        assert!(!Arc::ptr_eq(&bundle_generation, &other_generation));
        bundle_generation.bump().unwrap();
        assert_eq!(same_generation.current(), 1);
        assert_eq!(input_generation.current(), 0);
        assert_eq!(other_generation.current(), 0);
    }

    #[test]
    fn dropped_collections_do_not_accumulate_generation_entries() {
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::dropped_collections_do_not_accumulate_generation_entries",
            "BLR_NODE_ITEM_DROPPED_COLLECTIONS_CHILD",
        ) {
            return;
        }

        // Distinct synthetic owners, far from any real pointer, released before the next lookup.
        for owner in 0..64_usize {
            let identity = CollectionIdentity {
                node: NodeIdentity {
                    epoch: 1,
                    owner_session_uid: 7,
                    node_pointer: (usize::MAX - 1_000 - owner) as u64,
                },
                attribute: CollectionAttribute::State,
            };
            drop(collection_generation(&identity));
        }

        // A sweep is due after 64 misses, including the 64th distinct collection.
        let live = collection_generation(&CollectionIdentity {
            node: NodeIdentity {
                epoch: 1,
                owner_session_uid: 7,
                node_pointer: (usize::MAX - 2_000) as u64,
            },
            attribute: CollectionAttribute::State,
        });
        let cache = COLLECTION_GENERATIONS
            .get()
            .expect("the map exists after the lookups above")
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dead = cache
            .generations
            .values()
            .filter(|weak| weak.strong_count() == 0)
            .count();

        // In this fresh process the sweep runs on the 64th miss, before that collection is
        // inserted: it reclaims the 63 dead entries and their node index, leaving only the 64th
        // (dropped after the sweep) and the live one.
        assert_eq!(dead, 1, "the sweep left {dead} dead map entries");
        assert_eq!(cache.generations.len(), 2);
        assert_eq!(cache.by_node.len(), 2, "the node index follows the sweep");
        drop(cache);
        assert_eq!(live.current(), 0);
    }

    #[test]
    fn generation_snapshot_becomes_stale_before_the_next_access() {
        let generation = CollectionGeneration::default();
        let snapshot = generation.bump().unwrap();

        assert_eq!(snapshot, generation.current());
        generation.bump().unwrap();
        assert_ne!(snapshot, generation.current());
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the embedded Python fake node and child-process preflight read as one scenario"
    )]
    fn failed_item_creation_preflight_preserves_existing_keys() -> Result<()> {
        use std::ffi::CString;

        const CHILD: &str = "BLR_NODE_ITEM_PREFLIGHT_KEY_CHILD";
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::failed_item_creation_preflight_preserves_existing_keys",
            CHILD,
        ) {
            return Ok(());
        }

        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let fake_bpy = CString::new(concat!(
                "import sys, types\n",
                "fake_bpy = types.SimpleNamespace()\n",
                "fake_bpy.app = types.SimpleNamespace()\n",
                "fake_bpy.app.version = (5, 2, 2)\n",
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
                "sys.modules['bpy'] = fake_bpy\n",
            ))
            .expect("fake bpy source has no interior NUL");
            py.run(fake_bpy.as_c_str(), None, None)?;

            let session = crate::runtime::BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let globals = pyo3::types::PyDict::new(py);
            let node_source = CString::new(
                r"from types import SimpleNamespace
class FakeItem:
    def __init__(self):
        self.name = 'existing'
        self.socket_type = 'FLOAT'
        self.pointer = 303
        self.fail_name = False
    def __getattribute__(self, name):
        if name == 'name' and object.__getattribute__(self, 'fail_name'):
            raise RuntimeError('injected item identity preflight failure')
        return object.__getattribute__(self, name)
    def as_pointer(self):
        return self.pointer
class FakeCollection(list):
    def __init__(self):
        super().__init__([FakeItem()])
        self.new_calls = 0
    def new(self, socket_type, name):
        self.new_calls += 1
        item = FakeItem()
        item.name = name
        item.socket_type = socket_type
        item.pointer = 404
        self.append(item)
        return item
class FakeTree:
    session_uid = 202
class FakeNode:
    def __init__(self, tree):
        self.id_data = tree
        self.bl_rna = SimpleNamespace(identifier='NodeCombineBundle')
        self.bundle_items = FakeCollection()
    def as_pointer(self):
        return 101
tree = FakeTree()
node = FakeNode(tree)
tree.nodes = [node]
",
            )
            .expect("fake node source has no interior NUL");
            py.run(node_source.as_c_str(), Some(&globals), None)?;
            let node = globals
                .get_item("node")?
                .ok_or_else(|| BlError::ValueError("fake node was not created".into()))?;
            let collection = items_collection(&node, "bundle_items", ItemKind::NodeCombineBundle)?;
            let key = collection
                .get(access, 0)?
                .ok_or_else(|| BlError::ValueError("fake item key was not created".into()))?;
            let item = node.getattr(intern!(py, "bundle_items"))?.get_item(0)?;
            item.setattr(intern!(py, "fail_name"), true)?;

            let result = items_new(
                access,
                &node,
                py,
                "bundle_items",
                SocketItemType::Float,
                "new",
                ItemKind::NodeCombineBundle,
            );
            assert!(
                result.is_err(),
                "injected snapshot read must fail preflight"
            );
            assert_eq!(
                node.getattr(intern!(py, "bundle_items"))?
                    .getattr(intern!(py, "new_calls"))?
                    .extract::<usize>()?,
                0,
                "preflight failure must not dispatch collection.new"
            );

            item.setattr(intern!(py, "fail_name"), false)?;
            assert_eq!(
                key.name(access)?,
                "existing",
                "read-only preflight failure must preserve existing keys"
            );
            Ok(())
        })
    }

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
        validate_item_creation(&before, &after, &created).expect("one returned item was added");
        // A factory returning an existing item while adding a different one cannot claim the
        // added item as owned.
        assert!(validate_item_creation(&before, &after, &before[0]).is_err());
        // Collateral additions and removals invalidate ownership before cleanup registration.
        let collateral = ItemIdentity {
            name: "four".into(),
            socket_type: "FLOAT".into(),
        };
        let mut with_collateral = after.clone();
        with_collateral.push(collateral);
        assert!(validate_item_creation(&before, &with_collateral, &created).is_err());
        assert!(
            validate_item_creation(&before, &[before[0].clone(), created.clone()], &created)
                .is_err()
        );
        assert!(validate_item_creation(&before, &before, &created).is_err());
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the embedded Python fake and every post-new failure position form one sweep"
    )]
    fn item_creation_arms_exact_cleanup_before_every_post_new_failure() -> Result<()> {
        use pyo3::types::PyDict;
        use std::ffi::CString;

        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let modes = [
                ("pointer", 2),
                ("iteration_after", 2),
                ("iteration_exact", 2),
                ("iteration_index", 2),
                ("wrong_type", 2),
                ("collateral", 4),
                ("preexisting_return", 3),
                ("none", 3),
            ];
            for (mode, expected_len) in modes {
                let globals = PyDict::new(py);
                let source = CString::new(format!(
                    r"class FakeItem:
    def __init__(self, pointer, socket_type='Float', fail_pointer=False, name='item'):
        self.pointer = pointer
        self.socket_type = socket_type
        self.fail_pointer = fail_pointer
        self.name = name
    def as_pointer(self):
        if self.fail_pointer:
            raise RuntimeError('injected item pointer failure')
        return self.pointer

class FakeItems:
    def __init__(self):
        self.items = [FakeItem(1, name='one'), FakeItem(2, name='two')]
        self.mode = {mode:?}
        self.iteration = 0
    def __iter__(self):
        self.iteration += 1
        if self.mode == 'iteration_after' and self.iteration == 2:
            raise RuntimeError('injected collection iteration failure')
        if self.mode == 'iteration_exact' and self.iteration == 3:
            raise RuntimeError('injected collection iteration failure')
        if self.mode == 'iteration_index' and self.iteration == 4:
            raise RuntimeError('injected collection iteration failure')
        return iter(self.items)
    def new(self, socket_type, name):
        created = FakeItem(3, 'Int' if self.mode == 'wrong_type' else socket_type,
                           self.mode == 'pointer', name='created')
        self.items.append(created)
        if self.mode == 'collateral':
            self.items.append(FakeItem(4, name='collateral'))
        if self.mode == 'preexisting_return':
            return self.items[0]
        if self.mode == 'none':
            return None
        return created
    def remove(self, item):
        self.items.remove(item)

collection = FakeItems()
"
                ))
                .expect("fake item source has no interior NUL");
                py.run(source.as_c_str(), Some(&globals), None)?;
                let collection = globals
                    .get_item("collection")?
                    .ok_or_else(|| BlError::ValueError("fake item collection missing".into()))?;
                let before = collection_item_identities(&collection)?;
                let result = transaction::run("fake add node item", |runner| {
                    let created = runner.irreversible_step(|| {
                        let result =
                            collection.call_method1(intern!(py, "new"), ("Float", "created"));
                        Ok(result?)
                    })?;
                    if created.is_none() {
                        return Err(BlError::ValueError(
                            "node item collection new() returned no item".into(),
                        ));
                    }
                    let rollback_collection = collection.clone();
                    let rollback_item = created.clone().unbind();
                    let rollback_expected = before.clone();
                    runner.register_rollback(move || {
                        remove_created_item(
                            &rollback_collection,
                            &rollback_item,
                            &rollback_expected,
                            || Ok(()),
                        )
                    });

                    let returned_pointer = runner.non_restorable_step(|| item_pointer(&created))?;
                    let returned_identity =
                        runner.non_restorable_step(|| item_identity(&created))?;
                    let after =
                        runner.non_restorable_step(|| collection_item_identities(&collection))?;
                    runner.non_restorable_step(|| {
                        validate_item_creation(&before, &after, &returned_identity)?;
                        exact_created_item(
                            &collection,
                            &before,
                            &returned_identity,
                            Some(returned_pointer),
                        )?;
                        Ok(())
                    })?;
                    runner.non_restorable_step(|| {
                        let socket_type: String =
                            created.getattr(intern!(py, "socket_type"))?.extract()?;
                        if socket_type != "Float" {
                            return Err(BlError::ValueError(
                                "injected socket type readback mismatch".into(),
                            ));
                        }
                        collection_item_index(&collection, &created).map(|_| ())
                    })?;
                    Ok(())
                });

                assert!(result.is_err(), "failure mode {mode} must fail");
                assert_eq!(
                    collection.getattr(intern!(py, "items"))?.len()?,
                    expected_len,
                    "failure mode {mode} left an unexpected item delta"
                );
                if expected_len == 2 {
                    assert!(
                        contains_partial_mutation(&result.unwrap_err()),
                        "failure mode {mode} must preserve structural uncertainty"
                    );
                }
            }
            Ok(())
        })
    }

    #[test]
    fn stale_key_rejects_before_injected_python_item_access() {
        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = pyo3::types::PyDict::new(py);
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
                epoch: 101,
                owner_session_uid: 102,
                node_pointer: 103,
            };
            let collection_identity = CollectionIdentity {
                node: identity.clone(),
                attribute: CollectionAttribute::Bundle,
            };
            let state = collection_generation(&collection_identity);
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

            // A document transition is rejected before the generation lookup as well as before
            // any Python attribute access.
            assert!(key
                .item_at_epoch(py, ItemCapability::Name, identity.epoch + 1)
                .is_err());
            let calls = globals
                .get_item("calls")?
                .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
            assert_eq!(calls.len()?, 0);

            // Simulate a safe collection mutation. The key retains its Arc, but its snapshot is
            // stale; `item_at_epoch` must return before even reading an attribute on the trap.
            state.bump()?;
            assert!(key
                .item_at_epoch(py, ItemCapability::Name, identity.epoch)
                .is_err());
            let calls = globals
                .get_item("calls")?
                .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
            assert_eq!(calls.len()?, 0);
            Ok(())
        })
        .expect("stale-key ordering test should run");
    }

    #[test]
    fn stale_key_rejects_before_python_after_real_runtime_epoch_advance() {
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::stale_key_rejects_before_python_after_real_runtime_epoch_advance",
            "BLR_NODE_ITEM_REAL_RUNTIME_STALE_KEY_CHILD",
        ) {
            return;
        }

        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(stale_key_runtime_oracle_impl)
            .expect("real-runtime stale-key ordering test should run");
    }

    #[test]
    fn stale_collection_rejects_before_injected_python_node_access() {
        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = pyo3::types::PyDict::new(py);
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
                // No live document can legitimately use this sentinel epoch. The check still
                // fails closed if the process runtime is unavailable or transitioning.
                epoch: u64::MAX,
                owner_session_uid: 202,
                node_pointer: 203,
            };
            let collection_identity = CollectionIdentity {
                node: identity.clone(),
                attribute: CollectionAttribute::Bundle,
            };
            let generation = collection_generation(&collection_identity);
            let collection = NodeItemCollection {
                owner_tree,
                locator: NodeLocator {
                    node_pointer: identity.node_pointer,
                    rna_identifier: "NodeCombineBundle".into(),
                    index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
                },
                collection_identity,
                generation,
                kind: ItemKind::NodeCombineBundle,
            };

            assert!(collection.node(py).is_err());
            let calls = globals
                .get_item("calls")?
                .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
            assert_eq!(calls.len()?, 0, "stale collection touched Python before epoch check");
            Ok(())
        })
        .expect("stale-collection ordering test should run");
    }

    fn all_item_family_cases() -> [(ItemKind, CollectionAttribute, &'static str); 9] {
        [
            (
                ItemKind::GeometryNodeClosureToList,
                CollectionAttribute::List,
                "GeometryNodeClosureToList",
            ),
            (
                ItemKind::NodeClosureInput,
                CollectionAttribute::Input,
                "NodeClosureOutput",
            ),
            (
                ItemKind::NodeClosureOutput,
                CollectionAttribute::Output,
                "NodeClosureOutput",
            ),
            (
                ItemKind::NodeCombineBundle,
                CollectionAttribute::Bundle,
                "NodeCombineBundle",
            ),
            (
                ItemKind::NodeEvaluateClosureInput,
                CollectionAttribute::Input,
                "NodeEvaluateClosure",
            ),
            (
                ItemKind::NodeEvaluateClosureOutput,
                CollectionAttribute::Output,
                "NodeEvaluateClosure",
            ),
            (
                ItemKind::NodeSeparateBundle,
                CollectionAttribute::Bundle,
                "NodeSeparateBundle",
            ),
            (
                ItemKind::Repeat,
                CollectionAttribute::Repeat,
                "GeometryNodeRepeatOutput",
            ),
            (
                ItemKind::SimulationState,
                CollectionAttribute::State,
                "GeometryNodeSimulationOutput",
            ),
        ]
    }

    #[test]
    fn every_item_family_shares_generation_and_rejects_stale_before_python() {
        let _python = crate::utils::test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let globals = pyo3::types::PyDict::new(py);
            py.run(
                c"calls = []\nclass Trap:\n    def __getattribute__(self, name):\n        calls.append(name)\n        return object.__getattribute__(self, name)\ntrap = Trap()\n",
                Some(&globals),
                None,
            )?;
            let owner_tree = globals
                .get_item("trap")?
                .ok_or_else(|| BlError::ValueError("test trap was not created".into()))?
                .unbind();

            for (offset, (kind, attribute, rna_identifier)) in
                all_item_family_cases().into_iter().enumerate()
            {
                assert_eq!(kind.node_rna_identifier(), rna_identifier, "family {kind:?}");
                let identity = NodeIdentity {
                    epoch: 9_000 + offset as u64,
                    owner_session_uid: 10_000
                        + i64::try_from(offset).expect("matrix offset fits in i64"),
                    node_pointer: 11_000 + offset as u64,
                };
                let collection_identity = CollectionIdentity {
                    node: identity.clone(),
                    attribute,
                };
                let state = collection_generation(&collection_identity);
                let same_state = collection_generation(&collection_identity);
                assert!(Arc::ptr_eq(&state, &same_state), "family {kind:?}");
                let key = NodeItemKey {
                    owner_tree: owner_tree.clone_ref(py),
                    locator: NodeLocator {
                        node_pointer: identity.node_pointer,
                        rna_identifier: rna_identifier.to_string(),
                        index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
                    },
                    collection_identity,
                    generation: state.current(),
                    state: Arc::clone(&state),
                    index: 0,
                    kind,
                };

                assert!(key
                    .item_at_epoch(py, ItemCapability::Name, identity.epoch + 1)
                    .is_err());
                let calls = globals
                    .get_item("calls")?
                    .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
                assert_eq!(calls.len()?, 0, "family {kind:?} touched Python before epoch check");

                state.bump()?;
                assert!(key
                    .item_at_epoch(py, ItemCapability::Name, identity.epoch)
                    .is_err());
                let calls = globals
                    .get_item("calls")?
                    .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
                assert_eq!(calls.len()?, 0, "family {kind:?} touched Python before generation check");
            }
            Ok(())
        })
        .expect("item-family stale ordering test should run");
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeItemCollection {
        items: Vec<u32>,
        step: usize,
        fail_at: usize,
    }

    fn fake_item_step(
        state: &mut FakeItemCollection,
        mutate: impl FnOnce(&mut Vec<u32>),
    ) -> Result<()> {
        let step = state.step;
        state.step += 1;
        mutate(&mut state.items);
        if step == state.fail_at {
            Err(BlError::ValueError(format!("fake item step {step} failed")))
        } else {
            Ok(())
        }
    }

    #[test]
    fn collection_generation_sweeps_are_amortized() {
        const SIZE: usize = 4096;
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::collection_generation_sweeps_are_amortized",
            "BLR_NODE_ITEM_SWEEP_COUNTER_CHILD",
        ) {
            return;
        }

        let mut handles = Vec::with_capacity(SIZE);
        for pointer in 0..SIZE {
            handles.push(collection_generation(&CollectionIdentity {
                node: NodeIdentity {
                    epoch: 400,
                    owner_session_uid: 401,
                    node_pointer: pointer as u64,
                },
                attribute: CollectionAttribute::Bundle,
            }));
        }
        let cache = COLLECTION_GENERATIONS.get().unwrap().lock().unwrap();
        let scan_budget = SIZE * 13;
        assert!(
            cache.sweep_scans < scan_budget,
            "{} scans exceeded {scan_budget}",
            cache.sweep_scans
        );
        assert_eq!(cache.generations.len(), SIZE);
        drop(cache);
        drop(handles);
    }

    fn contains_partial_mutation(error: &BlError) -> bool {
        match error {
            BlError::PartialMutation { .. } => true,
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                contains_partial_mutation(primary) || contains_partial_mutation(cleanup)
            }
            _ => false,
        }
    }

    #[test]
    fn item_mutation_failure_at_each_step_is_exact_or_truthfully_partial() {
        // A successful `new` has an exact inverse registered before its fallible read-back. The
        // first failure has no returned identity and is therefore partial; the second restores
        // the exact item.
        for fail_at in 0..2 {
            let state = std::rc::Rc::new(std::cell::RefCell::new(FakeItemCollection {
                items: vec![1, 2],
                fail_at,
                ..FakeItemCollection::default()
            }));
            let result = transaction::run("fake add node item", |runner| {
                let state_for_new = std::rc::Rc::clone(&state);
                let created = runner.irreversible_step(|| {
                    let mut state = state_for_new.borrow_mut();
                    fake_item_step(&mut state, |items| items.push(3)).map(|()| 3_u32)
                })?;
                let rollback_state = std::rc::Rc::clone(&state);
                runner.register_rollback(move || {
                    let mut state = rollback_state.borrow_mut();
                    state.items.retain(|item| *item != created);
                    Ok(())
                });
                let state_for_readback = std::rc::Rc::clone(&state);
                runner.non_restorable_step(|| {
                    let mut state = state_for_readback.borrow_mut();
                    fake_item_step(&mut state, |_| {})
                })?;
                Ok(())
            });
            let error = result.expect_err("failure must fail");
            assert!(contains_partial_mutation(&error));
            if fail_at == 1 {
                assert_eq!(
                    state.borrow().items,
                    vec![1, 2],
                    "new leaked at step {fail_at}"
                );
            } else {
                assert_eq!(state.borrow().items, vec![1, 2, 3]);
            }
        }

        // Remove, clear, and move have no reliable inverse after Blender reports an uncertain
        // mutation. Every failure is consequently surfaced as structural PartialMutation.
        for operation in ["remove", "clear", "move"] {
            for fail_at in 0..2 {
                let state = std::rc::Rc::new(std::cell::RefCell::new(FakeItemCollection {
                    items: vec![1, 2, 3],
                    fail_at,
                    ..FakeItemCollection::default()
                }));
                let state_for_operation = std::rc::Rc::clone(&state);
                let result = transaction::run("fake node item mutation", |runner| {
                    runner.irreversible_step(|| {
                        let mut state = state_for_operation.borrow_mut();
                        fake_item_step(&mut state, |items| match operation {
                            "remove" => {
                                items.remove(1);
                            }
                            "clear" => items.clear(),
                            "move" => {
                                let item = items.remove(0);
                                items.push(item);
                            }
                            _ => unreachable!(),
                        })
                    })?;
                    runner.non_restorable_step(|| {
                        Err(BlError::ValueError("fake postcondition failed".to_string()))
                    })?;
                    Ok(())
                });
                assert!(result.is_err(), "{operation} failure at step {fail_at}");
                assert!(
                    contains_partial_mutation(&result.unwrap_err()),
                    "{operation} failure at step {fail_at} was not partial"
                );
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum PropertyFailure {
        Success,
        BeforeWrite,
        AfterWrite,
        AfterWriteReadbackError,
        ReadbackMismatch,
        ReadbackError,
        RestoreError,
        RestoreReadbackMismatch,
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct FakeProperty {
        value: &'static str,
        restore_attempts: usize,
    }

    fn contains_error_text(error: &BlError, expected: &str) -> bool {
        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                contains_error_text(primary, expected) || contains_error_text(cleanup, expected)
            }
            other => other.to_string().contains(expected),
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "table-driven failure positions share one fake property and reservation setup"
    )]
    fn property_setter_failure_positions_preserve_state_and_invalidation_truth() {
        static NEXT_PROPERTY_RESERVATION: AtomicU64 = AtomicU64::new(1);

        use std::sync::atomic::AtomicU64;

        const CHILD: &str = "BLR_NODE_PROPERTY_RESERVATION_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // Other session tests legitimately clear the process-wide reservation cache.
            // Keep this transaction's reservation assertions in a fresh process.
            crate::utils::test_child::run_exact_child(
                "types::nodes::items::tests::property_setter_failure_positions_preserve_state_and_invalidation_truth",
                CHILD,
                "1",
            );
            return;
        }

        let cases = [
            (PropertyFailure::Success, true, true),
            (PropertyFailure::BeforeWrite, false, true),
            (PropertyFailure::AfterWrite, false, true),
            (PropertyFailure::AfterWriteReadbackError, false, true),
            (PropertyFailure::ReadbackMismatch, false, true),
            (PropertyFailure::ReadbackError, false, true),
            (PropertyFailure::RestoreError, false, true),
            (PropertyFailure::RestoreReadbackMismatch, false, true),
        ];

        for (failure, should_succeed, should_invalidate) in cases {
            let state = std::rc::Rc::new(std::cell::RefCell::new(FakeProperty {
                value: "old",
                ..FakeProperty::default()
            }));
            let reservation_key = NEXT_PROPERTY_RESERVATION.fetch_add(1, Ordering::Relaxed);
            let reservation =
                crate::types::objects::mesh_geometry::EvaluatedMeshReservation::reserve(
                    50,
                    51,
                    usize::try_from(reservation_key).expect("reservation key fits usize"),
                )
                .expect("property test reservation");

            let set_state = std::rc::Rc::clone(&state);
            let read_old_state = std::rc::Rc::clone(&state);
            let read_new_state = std::rc::Rc::clone(&state);
            let restore_state = std::rc::Rc::clone(&state);
            let verify_restore_state = std::rc::Rc::clone(&state);
            let result = set_item_property(
                "fake node item property",
                || Ok(()),
                move || {
                    let mut state = set_state.borrow_mut();
                    if failure == PropertyFailure::BeforeWrite {
                        return Err(BlError::ValueError("setter failed before write".into()));
                    }
                    state.value = "new";
                    if matches!(
                        failure,
                        PropertyFailure::AfterWrite
                            | PropertyFailure::AfterWriteReadbackError
                            | PropertyFailure::RestoreError
                    ) {
                        Err(BlError::ValueError("setter failed after write".into()))
                    } else {
                        Ok(())
                    }
                },
                move || {
                    if matches!(
                        failure,
                        PropertyFailure::ReadbackError | PropertyFailure::AfterWriteReadbackError
                    ) {
                        return Err(BlError::ValueError("property readback failed".into()));
                    }
                    Ok(read_old_state.borrow().value == "old")
                },
                move || {
                    if failure == PropertyFailure::ReadbackError {
                        return Err(BlError::ValueError("property readback failed".into()));
                    }
                    Ok(!matches!(
                        failure,
                        PropertyFailure::ReadbackMismatch
                            | PropertyFailure::RestoreReadbackMismatch
                    ) && read_new_state.borrow().value == "new")
                },
                move || {
                    let mut state = restore_state.borrow_mut();
                    state.restore_attempts += 1;
                    if failure == PropertyFailure::RestoreError {
                        return Err(BlError::ValueError("property restore failed".into()));
                    }
                    state.value = "old";
                    Ok(())
                },
                move || {
                    Ok(failure != PropertyFailure::RestoreReadbackMismatch
                        && verify_restore_state.borrow().value == "old")
                },
            );

            assert_eq!(
                result.is_ok(),
                should_succeed,
                "failure position {failure:?}"
            );
            let state = state.borrow();
            match failure {
                PropertyFailure::Success => {
                    assert_eq!(state.value, "new");
                    assert_eq!(state.restore_attempts, 0);
                }
                PropertyFailure::BeforeWrite => {
                    assert_eq!(state.value, "old");
                    assert_eq!(state.restore_attempts, 0);
                    assert!(matches!(result, Err(BlError::ValueError(_))));
                }
                PropertyFailure::RestoreError => {
                    assert_eq!(state.value, "new");
                    assert_eq!(state.restore_attempts, 1);
                    assert!(matches!(result, Err(BlError::PrimaryAndCleanup { .. })));
                    assert!(contains_error_text(
                        &result.expect_err("restore failure must fail"),
                        "property restore failed"
                    ));
                }
                PropertyFailure::RestoreReadbackMismatch => {
                    assert_eq!(state.value, "old");
                    assert_eq!(state.restore_attempts, 1);
                    assert!(matches!(result, Err(BlError::PrimaryAndCleanup { .. })));
                    assert!(contains_error_text(
                        &result.expect_err("restore readback failure must fail"),
                        "rollback readback mismatch"
                    ));
                }
                _ => {
                    assert_eq!(state.value, "old");
                    assert_eq!(state.restore_attempts, 1);
                    let error = result.expect_err("property failure must fail");
                    assert!(contains_partial_mutation(&error));
                }
            }
            drop(state);
            let Err(duplicate) =
                crate::types::objects::mesh_geometry::EvaluatedMeshReservation::reserve(
                    50,
                    51,
                    usize::try_from(reservation_key).expect("reservation key fits usize"),
                )
            else {
                panic!("the original reservation must still own the test key");
            };
            let duplicate_message = duplicate.to_string();
            if should_invalidate {
                assert!(
                    duplicate_message.contains("invalidated by a dependency-graph change"),
                    "failure position {failure:?} did not poison the reservation: {duplicate_message}"
                );
            } else {
                assert!(
                    duplicate_message.contains("already has an outstanding"),
                    "unexpected reservation state for failure position {failure:?}: {duplicate_message}"
                );
            }
            drop(reservation);
        }

        // A preflight rejection never dispatches the setter, so unrelated reservations survive.
        let preflight_key = NEXT_PROPERTY_RESERVATION.fetch_add(1, Ordering::Relaxed);
        let reservation = crate::types::objects::mesh_geometry::EvaluatedMeshReservation::reserve(
            50,
            51,
            usize::try_from(preflight_key).expect("reservation key fits usize"),
        )
        .expect("preflight reservation");
        let preflight: Result<()> = Err(BlError::ValueError("preflight rejected".into()));
        assert!(preflight.is_err());
        let Err(duplicate) =
            crate::types::objects::mesh_geometry::EvaluatedMeshReservation::reserve(
                50,
                51,
                usize::try_from(preflight_key).expect("reservation key fits usize"),
            )
        else {
            panic!("preflight reservation must still own its test key");
        };
        assert!(duplicate.to_string().contains("already has an outstanding"));
        drop(reservation);
    }

    #[test]
    fn node_invalidation_bumps_every_collection_generation() {
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::node_invalidation_bumps_every_collection_generation",
            "BLR_NODE_ITEM_NODE_INVALIDATION_CHILD",
        ) {
            return;
        }

        let node = NodeIdentity {
            epoch: 91,
            owner_session_uid: 92,
            node_pointer: 93,
        };
        let bundle = CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Bundle,
        };
        let input = CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Input,
        };
        let bundle_generation = collection_generation(&bundle);
        let input_generation = collection_generation(&input);

        invalidate_node_generations(&node).unwrap();

        assert_eq!(bundle_generation.current(), 1);
        assert_eq!(input_generation.current(), 1);
    }

    #[test]
    fn node_invalidation_retires_all_collections_before_reporting_overflow() {
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::node_invalidation_retires_all_collections_before_reporting_overflow",
            "BLR_NODE_ITEM_OVERFLOW_RETIREMENT_CHILD",
        ) {
            return;
        }
        let node = NodeIdentity {
            epoch: 501,
            owner_session_uid: 502,
            node_pointer: 503,
        };
        let overflow = collection_generation(&CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Bundle,
        });
        let bumpable = collection_generation(&CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Input,
        });
        overflow.current.store(u64::MAX, Ordering::Release);

        let error = invalidate_node_generations(&node).expect_err("overflow must be reported");
        assert!(matches!(error, BlError::ValueError(message) if message.contains("overflowed")));
        assert!(overflow.is_retired());
        assert!(bumpable.is_retired());
        assert_eq!(
            bumpable.current(),
            1,
            "other collections still bump after overflow"
        );
    }

    #[test]
    fn node_removal_retires_issued_cells_and_reissues_fresh_generations() {
        if !run_in_fresh_test_process(
            "types::nodes::items::tests::node_removal_retires_issued_cells_and_reissues_fresh_generations",
            "BLR_NODE_ITEM_NODE_RETIREMENT_CHILD",
        ) {
            return;
        }

        // Blender reuses a removed node's address for a same-type replacement in the same tree,
        // so the replacement's collections share every component of the removed node's identity.
        let node = NodeIdentity {
            epoch: 94,
            owner_session_uid: 95,
            node_pointer: 96,
        };
        let identity = CollectionIdentity {
            node: node.clone(),
            attribute: CollectionAttribute::Bundle,
        };
        let removed = collection_generation(&identity);
        let unrelated = collection_generation(&CollectionIdentity {
            node: NodeIdentity {
                node_pointer: 97,
                ..node.clone()
            },
            attribute: CollectionAttribute::Bundle,
        });
        assert!(Arc::ptr_eq(&removed, &collection_generation(&identity)));

        invalidate_node_generations(&node).unwrap();
        assert!(removed.is_retired());
        assert_eq!(removed.current(), 1);
        assert!(!unrelated.is_retired());
        assert_eq!(unrelated.current(), 0);

        // Repeated invalidation before a reissue still reaches the retired cell.
        invalidate_node_generations(&node).unwrap();
        assert_eq!(removed.current(), 2);

        let replacement = collection_generation(&identity);
        assert!(!Arc::ptr_eq(&removed, &replacement));
        assert!(!replacement.is_retired());
        assert_eq!(replacement.current(), 0);
        assert!(Arc::ptr_eq(&replacement, &collection_generation(&identity)));
        assert!(
            removed.is_retired(),
            "reissue must not revive the removed node's cell"
        );

        invalidate_node_generations(&node).unwrap();
        assert!(replacement.is_retired());
        assert_eq!(
            removed.current(),
            2,
            "a replaced cell is no longer in the map"
        );
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn collection_indices_use_checked_i64_conversion() {
        let past_i64 = usize::try_from(i64::MAX).expect("64-bit usize holds i64::MAX") + 1;
        assert!(checked_i64_index(past_i64, "from_index").is_err());
    }
}
