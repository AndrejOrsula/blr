//! Shared socket and structure vocabulary and generated conversions.
use blr_sys::bpy::types::{
    GeometryNodeClosureToListItem_socket_type, GeometryNodeClosureToListItem_structure_type,
    NodeClosureInputItem_socket_type, NodeClosureInputItem_structure_type,
    NodeClosureOutputItem_socket_type, NodeClosureOutputItem_structure_type,
    NodeCombineBundleItem_socket_type, NodeCombineBundleItem_structure_type,
    NodeEvaluateClosureInputItem_socket_type, NodeEvaluateClosureInputItem_structure_type,
    NodeEvaluateClosureOutputItem_socket_type, NodeEvaluateClosureOutputItem_structure_type,
    NodeGetBundleItem_socket_type, NodeGetBundleItem_structure_type,
    NodeSeparateBundleItem_socket_type, NodeSeparateBundleItem_structure_type,
    NodeStoreBundleItem_socket_type, NodeStoreBundleItem_structure_type, RepeatItem_socket_type,
    SimulationStateItem_socket_type,
};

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
    GeometryNodeClosureToListItem_socket_type,
    NodeClosureInputItem_socket_type,
    NodeClosureOutputItem_socket_type,
    NodeCombineBundleItem_socket_type,
    NodeEvaluateClosureInputItem_socket_type,
    NodeEvaluateClosureOutputItem_socket_type,
    NodeGetBundleItem_socket_type,
    NodeSeparateBundleItem_socket_type,
    NodeStoreBundleItem_socket_type,
    RepeatItem_socket_type,
    SimulationStateItem_socket_type,
);

impl_structure_type_conversions!(
    GeometryNodeClosureToListItem_structure_type,
    NodeClosureInputItem_structure_type,
    NodeClosureOutputItem_structure_type,
    NodeCombineBundleItem_structure_type,
    NodeEvaluateClosureInputItem_structure_type,
    NodeEvaluateClosureOutputItem_structure_type,
    NodeGetBundleItem_structure_type,
    NodeSeparateBundleItem_structure_type,
    NodeStoreBundleItem_structure_type,
);
