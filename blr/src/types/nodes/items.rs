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
//! shared enums (e.g. `item.set_structure_type(py, &StructureType::Field.into())?`).
//!
//! Mutation helpers call the collection attribute duck-typed (`getattr` + `call_method`): on
//! Blender 5.2, RNA collections can fail `isinstance` against their own generated class, so
//! bridging through the generated `*Items::from_py_any` would error at runtime.
//!
//! # Validity
//!
//! Item references returned by the add helpers are valid only until the next mutation
//! (`new`/`remove`/`clear`/`move`) of the SAME collection: Blender reallocates the collection's
//! item storage on every `new` call, so a stale reference can crash the process on property
//! access — reading a string property (`.name`) on one SIGSEGVs immediately (probe-verified on
//! 5.2.0 final). Re-fetch the item through the node's collection accessor (e.g.
//! `node.bundle_items(py)?.get(py, i)?`) after any such mutation before reading it again.
//! Different collections on the same node (e.g. `input_items` vs `output_items`) do not
//! invalidate each other.

use crate::result::Result;
use pyo3::{intern, prelude::*};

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
    #[allow(dead_code)] // exercised by the drift tests below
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
    #[allow(dead_code)] // exercised by the drift tests below
    pub(crate) const ALL: [Self; 6] = [
        Self::Auto,
        Self::Dynamic,
        Self::Field,
        Self::Grid,
        Self::List,
        Self::Single,
    ];

    /// The RNA identifier (matches the generated enums' `as_py_name`).
    #[allow(dead_code)] // exercised by the drift tests below; Task 2/3 use `StructureType::into()` directly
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

/// Adds an item to a node's item collection (`node.<attr>.new(socket_type, name)`), duck-typed on
/// the bound collection attribute.
pub(crate) fn items_new<I>(
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    socket_type: SocketItemType,
    name: &str,
) -> Result<I>
where
    I: for<'a, 'py> FromPyObject<'a, 'py>,
{
    Ok(node
        .getattr(attr)?
        .call_method1(intern!(py, "new"), (socket_type.token(), name))?
        .extract::<I>()
        .map_err(Into::<PyErr>::into)?)
}

/// Removes an item from a node's item collection (`node.<attr>.remove(item)`).
pub(crate) fn items_remove(
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    item: &Bound<'_, PyAny>,
) -> Result<()> {
    node.getattr(attr)?
        .call_method1(intern!(py, "remove"), (item,))?;
    Ok(())
}

/// Clears a node's item collection (`node.<attr>.clear()`).
pub(crate) fn items_clear(node: &Bound<'_, PyAny>, py: Python<'_>, attr: &str) -> Result<()> {
    node.getattr(attr)?.call_method0(intern!(py, "clear"))?;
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
    node.getattr(attr)?
        .call_method1(intern!(py, "move"), (from_index as i64, to_index as i64))?;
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
    let coll = node.getattr(attr)?;
    let item = coll.get_item(index)?;
    coll.call_method1(intern!(py, "remove"), (item,))?;
    Ok(())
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
}
