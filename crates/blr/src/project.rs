//! Safe and idiomatic interface for a Blender project.
mod blend_project;
mod object_edit;

pub use blend_project::BlendProject;
pub use object_edit::{
    ObjectEditReport, ObjectEditState, ObjectInventory, ObjectInventoryScope, ObjectNameSelection,
    ObjectRotation, ObjectSelector, ObjectSnapshot, ObjectTransform, ObjectTransformEdit,
};
