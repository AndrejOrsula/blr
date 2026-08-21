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
//!
//! # Validity
//!
//! Safe item APIs return [`NodeItemKey`] rather than generated item wrappers. A key retains the
//! owner node and carries a stable collection identity (owner plus attribute), generation, and
//! index. Every safe collection mutation advances the collection generation before calling
//! Python; every key operation checks identity and generation before re-fetching the collection
//! proxy and then the item by index. A stale key therefore returns an error before Blender can
//! dereference an invalid item pointer. Different collections have independent generations.
//!
//! Generated item wrappers remain available through the explicit [`blr_sys`] raw
//! tier only. The hand-layer exports intentionally do not re-export their generated methods.

use crate::{error::BlError, result::Result, runtime::SessionAccess};
use pyo3::{intern, prelude::*};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Stable identity for one logical item collection.
///
/// Blender may create a new Python proxy for each collection attribute read, so proxy address is
/// not identity. The owning node proxy is stable while a key retains it, and the attribute
/// discriminates independent collections on that node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CollectionIdentity {
    owner: usize,
    attribute: CollectionAttribute,
}

impl CollectionIdentity {
    fn from_node(node: &Bound<'_, PyAny>, attribute: &str) -> Result<Self> {
        Ok(Self {
            owner: node.as_ptr() as usize,
            attribute: CollectionAttribute::from_name(attribute)?,
        })
    }
}

/// Per-collection generation state. This is deliberately host-testable without Python.
#[derive(Debug, Default)]
struct CollectionGeneration {
    current: AtomicU64,
}

impl CollectionGeneration {
    fn current(&self) -> u64 {
        self.current.load(Ordering::Acquire)
    }

    fn bump(&self) -> Result<u64> {
        self.current
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |generation| {
                generation.checked_add(1)
            })
            .map_err(|_| BlError::ValueError("node item collection generation overflowed".into()))
            .map(|generation| generation + 1)
    }
}

static COLLECTION_GENERATIONS: OnceLock<
    Mutex<HashMap<CollectionIdentity, Weak<CollectionGeneration>>>,
> = OnceLock::new();

fn collection_generation(identity: CollectionIdentity) -> Arc<CollectionGeneration> {
    let generations = COLLECTION_GENERATIONS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut generations = generations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(generation) = generations.get(&identity).and_then(Weak::upgrade) {
        return generation;
    }

    // Reclaim entries whose collections are gone. Without this the map keeps one entry per distinct
    // (node pointer, attribute) pair for the process lifetime. Dropping them is safe: an address can
    // only be reused once every key holding that node has been released, and a reused address then
    // starts from a fresh generation either way. Only a miss pays for the sweep.
    generations.retain(|_, weak| weak.strong_count() > 0);

    let generation = Arc::new(CollectionGeneration::default());
    generations.insert(identity, Arc::downgrade(&generation));
    generation
}

/// Opaque safe access to one dynamic node-item collection.
///
/// Unlike the generated `PyCollection<T>`, this collection never yields a generated item
/// wrapper. [`get`](Self::get) yields a generation-checked [`NodeItemKey`] instead.
pub struct NodeItemCollection {
    owner: Py<PyAny>,
    collection_identity: CollectionIdentity,
    generation: Arc<CollectionGeneration>,
    kind: ItemKind,
}

impl NodeItemCollection {
    fn from_node(node: &Bound<'_, PyAny>, attribute: &str, kind: ItemKind) -> Result<Self> {
        let collection_identity = CollectionIdentity::from_node(node, attribute)?;
        Ok(Self {
            owner: node.clone().unbind(),
            collection_identity,
            generation: collection_generation(collection_identity),
            kind,
        })
    }

    fn collection<'py>(&self, py: Python<'py>) -> Result<Bound<'py, PyAny>> {
        let owner = self.owner.bind(py);
        let current_identity = CollectionIdentity {
            owner: owner.as_ptr() as usize,
            attribute: self.collection_identity.attribute,
        };
        if current_identity != self.collection_identity {
            return Err(BlError::ValueError(
                "node item collection owner identity changed".into(),
            ));
        }
        Ok(owner.getattr(self.collection_identity.attribute.name())?)
    }

    /// Returns the current number of items.
    pub fn len(&self, access: SessionAccess<'_, '_>) -> Result<usize> {
        let py = access.raw_python();
        Ok(self.collection(py)?.len()?)
    }

    /// Returns a fresh key for `index`, or `None` when the index is out of range.
    pub fn get(&self, access: SessionAccess<'_, '_>, index: usize) -> Result<Option<NodeItemKey>> {
        let py = access.raw_python();
        if index >= self.len(access)? {
            return Ok(None);
        }

        Ok(Some(NodeItemKey {
            owner: self.owner.clone_ref(py),
            collection_identity: self.collection_identity,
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
pub struct NodeItemKey {
    owner: Py<PyAny>,
    collection_identity: CollectionIdentity,
    generation: u64,
    state: Arc<CollectionGeneration>,
    index: usize,
    kind: ItemKind,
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
        collection_identity: CollectionIdentity,
        expected_kind: Option<ItemKind>,
    ) -> Result<()> {
        if expected_kind.is_some_and(|kind| kind != self.kind) {
            return Err(BlError::TypeError(
                "node item key belongs to a different item family".into(),
            ));
        }
        if collection_identity != self.collection_identity {
            return Err(BlError::ValueError(
                "node item key belongs to a different collection".into(),
            ));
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

    fn item<'py>(&self, py: Python<'py>, capability: ItemCapability) -> Result<Bound<'py, PyAny>> {
        self.supports(capability)?;
        let owner = self.owner.bind(py);
        let collection_identity = CollectionIdentity {
            owner: owner.as_ptr() as usize,
            attribute: self.collection_identity.attribute,
        };
        self.validate_collection(collection_identity, None)?;
        let collection = owner.getattr(self.collection_identity.attribute.name())?;
        Ok(collection.get_item(self.index)?)
    }

    /// Reads the item's name after validating the key.
    pub fn name(&self, access: SessionAccess<'_, '_>) -> Result<String> {
        let py = access.raw_python();
        Ok(self
            .item(py, ItemCapability::Name)?
            .getattr(intern!(py, "name"))?
            .extract()?)
    }

    /// Changes the item's name after validating the key.
    pub fn set_name(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<()> {
        let py = access.raw_python();
        self.item(py, ItemCapability::Name)?
            .setattr(intern!(py, "name"), name)?;
        Ok(())
    }

    /// Reads the item's shared socket type after validating the key.
    pub fn socket_type(&self, access: SessionAccess<'_, '_>) -> Result<SocketItemType> {
        let py = access.raw_python();
        let item = self.item(py, ItemCapability::SocketType)?;
        let token: String = item.getattr(intern!(py, "socket_type"))?.extract()?;
        SocketItemType::from_token(&token)
            .ok_or_else(|| BlError::ValueError(format!("unknown node item socket type '{token}'")))
    }

    /// Changes the item's socket type after validating the key.
    pub fn set_socket_type(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
    ) -> Result<()> {
        let py = access.raw_python();
        self.item(py, ItemCapability::SocketType)?
            .setattr(intern!(py, "socket_type"), socket_type.token())?;
        Ok(())
    }

    /// Reads the item's shared structure type after validating the key.
    pub fn structure_type(&self, access: SessionAccess<'_, '_>) -> Result<StructureType> {
        let py = access.raw_python();
        let item = self.item(py, ItemCapability::StructureType)?;
        let token: String = item.getattr(intern!(py, "structure_type"))?.extract()?;
        StructureType::from_token(&token).ok_or_else(|| {
            BlError::ValueError(format!("unknown node item structure type '{token}'"))
        })
    }

    /// Changes the item's structure type after validating the key.
    pub fn set_structure_type(
        &self,
        access: SessionAccess<'_, '_>,
        structure_type: StructureType,
    ) -> Result<()> {
        let py = access.raw_python();
        self.item(py, ItemCapability::StructureType)?
            .setattr(intern!(py, "structure_type"), structure_type.token())?;
        Ok(())
    }

    /// Reads a simulation item's attribute domain after validating the key.
    pub fn attribute_domain(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<blr_sys::bpy::types::SimulationStateItem_attribute_domain> {
        let py = access.raw_python();
        Ok(self
            .item(py, ItemCapability::AttributeDomain)?
            .getattr(intern!(py, "attribute_domain"))?
            .extract()?)
    }

    /// Changes a simulation item's attribute domain after validating the key.
    pub fn set_attribute_domain(
        &self,
        access: SessionAccess<'_, '_>,
        domain: &blr_sys::bpy::types::SimulationStateItem_attribute_domain,
    ) -> Result<()> {
        let py = access.raw_python();
        self.item(py, ItemCapability::AttributeDomain)?
            .setattr(intern!(py, "attribute_domain"), domain)?;
        Ok(())
    }

    /// Reads the list item's Blender identifier after validating the key.
    pub fn identifier(&self, access: SessionAccess<'_, '_>) -> Result<i64> {
        let py = access.raw_python();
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

/// Adds an item to a node's item collection (`node.<attr>.new(socket_type, name)`), duck-typed on
/// the bound collection attribute.
pub(crate) fn items_new(
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    socket_type: SocketItemType,
    name: &str,
    kind: ItemKind,
) -> Result<NodeItemKey> {
    let collection_identity = CollectionIdentity::from_node(node, attr)?;
    let state = collection_generation(collection_identity);
    let generation = state.bump()?;

    let collection = node.getattr(attr)?;
    collection.call_method1(intern!(py, "new"), (socket_type.token(), name))?;
    let index = collection
        .len()?
        .checked_sub(1)
        .ok_or_else(|| BlError::ValueError("node item collection was empty after new()".into()))?;

    Ok(NodeItemKey {
        owner: node.clone().unbind(),
        collection_identity,
        generation,
        state,
        index,
        kind,
    })
}

/// Removes an item from a node's item collection (`node.<attr>.remove(item)`).
pub(crate) fn items_remove(
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    item: &NodeItemKey,
    kind: ItemKind,
) -> Result<()> {
    let collection_identity = CollectionIdentity::from_node(node, attr)?;
    item.validate_collection(collection_identity, Some(kind))?;
    let state = collection_generation(collection_identity);
    state.bump()?;
    let collection = node.getattr(attr)?;
    let current_item = collection.get_item(item.index)?;
    collection.call_method1(intern!(py, "remove"), (current_item,))?;
    Ok(())
}

/// Clears a node's item collection (`node.<attr>.clear()`).
pub(crate) fn items_clear(node: &Bound<'_, PyAny>, py: Python<'_>, attr: &str) -> Result<()> {
    let collection_identity = CollectionIdentity::from_node(node, attr)?;
    let state = collection_generation(collection_identity);
    state.bump()?;
    let collection = node.getattr(attr)?;
    collection.call_method0(intern!(py, "clear"))?;
    Ok(())
}

/// Reorders a node's item collection (`node.<attr>.move(from_index, to_index)`).
pub(crate) fn items_move(
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    from_index: usize,
    to_index: usize,
) -> Result<()> {
    let from_index = checked_i64_index(from_index, "from_index")?;
    let to_index = checked_i64_index(to_index, "to_index")?;
    let collection_identity = CollectionIdentity::from_node(node, attr)?;
    let state = collection_generation(collection_identity);
    state.bump()?;
    let collection = node.getattr(attr)?;
    collection.call_method1(intern!(py, "move"), (from_index, to_index))?;
    Ok(())
}

/// Removes the item at `index` from a node's item collection (fetches a fresh handle via
/// `node.<attr>[index]` and passes it to `remove` — the safe idiom when no live handle for
/// the item exists; see the module docs on handle validity).
pub(crate) fn items_remove_at(
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    index: usize,
) -> Result<()> {
    let collection_identity = CollectionIdentity::from_node(node, attr)?;
    let state = collection_generation(collection_identity);
    state.bump()?;
    let collection = node.getattr(attr)?;
    let item = collection.get_item(index)?;
    collection.call_method1(intern!(py, "remove"), (item,))?;
    Ok(())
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
    fn collection_identity_is_stable_per_owner_and_attribute() {
        let bundle = CollectionIdentity {
            owner: usize::MAX - 10,
            attribute: CollectionAttribute::Bundle,
        };
        let same_bundle = CollectionIdentity {
            owner: usize::MAX - 10,
            attribute: CollectionAttribute::Bundle,
        };
        let input = CollectionIdentity {
            owner: usize::MAX - 10,
            attribute: CollectionAttribute::Input,
        };
        let other_owner = CollectionIdentity {
            owner: usize::MAX - 11,
            attribute: CollectionAttribute::Bundle,
        };

        let bundle_generation = collection_generation(bundle);
        let same_generation = collection_generation(same_bundle);
        let input_generation = collection_generation(input);
        let other_generation = collection_generation(other_owner);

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
        // Distinct synthetic owners, far from any real pointer, released before the next lookup.
        for owner in 0..32_usize {
            let identity = CollectionIdentity {
                owner: usize::MAX - 1_000 - owner,
                attribute: CollectionAttribute::State,
            };
            drop(collection_generation(identity));
        }

        // The sweep runs on the next miss, so take one more identity and then measure.
        let live = collection_generation(CollectionIdentity {
            owner: usize::MAX - 2_000,
            attribute: CollectionAttribute::State,
        });
        let generations = COLLECTION_GENERATIONS
            .get()
            .expect("the map exists after the lookups above");
        let dead = generations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .filter(|weak| weak.strong_count() == 0)
            .count();

        assert_eq!(dead, 0, "released collections must not retain map entries");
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

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn collection_indices_use_checked_i64_conversion() {
        assert!(checked_i64_index(i64::MAX as usize + 1, "from_index").is_err());
    }
}
