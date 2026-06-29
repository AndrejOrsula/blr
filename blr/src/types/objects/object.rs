//! Ergonomics for the generated [`Object`] newtype.
//!
//! The per-subtype object newtypes and the `Object` -> subtype downcasts are provided by
//! `blr_sys` (generic `PyObjectBase::downcast::<T>()`). The hand layer keeps only the workflow
//! ergonomics that survive the migration, rebased onto `blr_sys` + the [`crate::math`] layer and
//! standardized on `f64`. Operator calls go through `bpy::ops_call` (keyword dict) because the
//! generated operators are all-positional/all-required.
use crate::{
    bpy,
    enums::{Alignment, OriginCenter, OriginType},
    error::BlError,
    math,
    result::Result,
};
use blr_sys::bpy::types::{
    BlendDataMethods, Constraint, Constraint_type, Light_type, Modifier, ModifierMethods,
    Modifier_type, Object, ObjectMethods, Object_mode, Object_type, ViewLayerMethods,
};
use nalgebra::UnitQuaternion;
use pyo3::{intern, prelude::*, types::PyDict};

/// Returns the active object, erroring if there is none.
fn active_object_required(py: Python) -> Result<Object> {
    bpy::context_manifest::active_object(py)?
        .ok_or_else(|| BlError::ValueError("There is no active object".to_string()))
}

/// Ergonomic extension methods for the generated [`Object`] newtype.
///
/// Bring this trait into scope to call the constructors and transform helpers, e.g.
/// `use blr::types::ObjectExt;` then `Object::new_mesh(py, [0.0; 3], [0.0; 3])`.
pub trait ObjectExt: Sized {
    fn new_camera(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object>;
    fn new_empty(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object>;
    fn new_light(
        py: Python,
        r#type: Light_type,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object>;
    fn new_mesh(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object>;
    fn new_pointcloud(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object>;
    fn new_text(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object>;
    fn new_volume(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object>;

    fn from_name(py: Python, name: &str) -> Result<Object>;
    fn from_active(py: Python) -> Result<Option<Object>>;

    fn set_active(&self, py: Python) -> Result<()>;
    fn delete(self, py: Python) -> Result<()>;
    fn object_type(&self, py: Python) -> Result<Object_type>;

    fn translate(&self, py: Python, translation: [f64; 3]) -> Result<()>;
    fn rotate_euler(&self, py: Python, rotation: [f64; 3]) -> Result<()>;
    fn rotate_quaternion(&self, py: Python, rotation: UnitQuaternion<f64>) -> Result<()>;
    fn resize(&self, py: Python, size: [f64; 3]) -> Result<()>;

    fn set_mode(&self, py: Python, mode: Object_mode) -> Result<()>;
    fn set_origin(&self, py: Python, r#type: OriginType, center: OriginCenter) -> Result<()>;
    fn force_object_mode(py: Python) -> Result<()>;

    /// Adds a modifier of the given type and returns the newly created modifier.
    fn add_modifier(&self, py: Python, modifier_type: Modifier_type) -> Result<Modifier>;
    /// Removes the given modifier from this object's modifier stack.
    fn remove_modifier(&self, py: Python, modifier: &Modifier) -> Result<()>;
    /// Removes every modifier from this object's modifier stack.
    fn clear_modifiers(&self, py: Python) -> Result<()>;

    /// Parents this object to `parent`. With `keep_transform`, the object keeps its current world
    /// transform (Blender's `matrix_parent_inverse` is set to the parent's inverse world matrix).
    fn parent_to(&self, py: Python, parent: &Object, keep_transform: bool) -> Result<()>;
    /// Clears this object's parent (sets `parent` to `None`).
    fn clear_parent(&self, py: Python) -> Result<()>;

    /// Adds a constraint of the given type to this object and returns it.
    fn add_constraint(&self, py: Python, constraint_type: Constraint_type) -> Result<Constraint>;
    /// Removes the given constraint from this object.
    fn remove_constraint(&self, py: Python, constraint: &Constraint) -> Result<()>;
    /// Removes every constraint from this object.
    fn clear_constraints(&self, py: Python) -> Result<()>;
}

/// Builds the `align`/`location`/`rotation`/`scale` keyword set shared by `object.*_add` ops.
fn transform_kwargs<'py>(
    py: Python<'py>,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<Bound<'py, PyDict>> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "align"), Alignment::World)?;
    kwargs.set_item(intern!(py, "location"), location)?;
    kwargs.set_item(intern!(py, "rotation"), rotation)?;
    kwargs.set_item(intern!(py, "scale"), [1.0_f64, 1.0, 1.0])?;
    Ok(kwargs)
}

impl ObjectExt for Object {
    fn new_camera(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "camera_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_empty(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), "PLAIN_AXES")?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        bpy::ops_call(py, "object", "empty_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_light(
        py: Python,
        r#type: Light_type,
        location: [f64; 3],
        rotation: [f64; 3],
    ) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), r#type.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        bpy::ops_call(py, "object", "light_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_mesh(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "type"), Object_type::Mesh.as_py_name())?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "add", &kwargs)?;
        active_object_required(py)
    }

    fn new_pointcloud(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        // `object.pointcloud_add` only registers when the experimental point-cloud preference is
        // enabled; `object.pointcloud_random_add` is the always-available operator in Blender 5.2
        // and takes the same align/location/rotation/scale arguments.
        bpy::ops_call(py, "object", "pointcloud_random_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_text(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        kwargs.set_item(intern!(py, "radius"), 1.0_f64)?;
        kwargs.set_item(intern!(py, "enter_editmode"), false)?;
        bpy::ops_call(py, "object", "text_add", &kwargs)?;
        active_object_required(py)
    }

    fn new_volume(py: Python, location: [f64; 3], rotation: [f64; 3]) -> Result<Object> {
        Self::force_object_mode(py)?;
        let kwargs = transform_kwargs(py, location, rotation)?;
        bpy::ops_call(py, "object", "volume_add", &kwargs)?;
        active_object_required(py)
    }

    fn from_name(py: Python, name: &str) -> Result<Object> {
        bpy::data(py)?
            .objects(py)?
            .get_by_key(py, name)?
            .ok_or_else(|| BlError::ValueError(format!("There is no object named '{name}'")))
    }

    fn from_active(py: Python) -> Result<Option<Object>> {
        bpy::context_manifest::active_object(py)
    }

    fn set_active(&self, py: Python) -> Result<()> {
        let view_layer = bpy::context::view_layer(py)?;
        view_layer
            .objects(py)?
            .bind(py)
            .setattr(intern!(py, "active"), self.bind(py))?;
        Ok(())
    }

    fn delete(self, py: Python) -> Result<()> {
        let objects = bpy::data(py)?.objects(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "do_unlink"), true)?;
        objects
            .bind(py)
            .call_method(intern!(py, "remove"), (self.bind(py),), Some(&kwargs))?;
        Ok(())
    }

    fn object_type(&self, py: Python) -> Result<Object_type> {
        Ok(self.r#type(py)?)
    }

    fn translate(&self, py: Python, translation: [f64; 3]) -> Result<()> {
        let location = math::vec3_from(self.location(py)?) + math::vec3_from(translation);
        self.set_location(py, &math::vec3_to(&location))?;
        Ok(())
    }

    fn rotate_euler(&self, py: Python, rotation: [f64; 3]) -> Result<()> {
        let current = self.rotation_euler(py)?;
        let result = [
            current[0] + rotation[0],
            current[1] + rotation[1],
            current[2] + rotation[2],
        ];
        self.set_rotation_euler(py, &result)?;
        Ok(())
    }

    fn rotate_quaternion(&self, py: Python, rotation: UnitQuaternion<f64>) -> Result<()> {
        let current = math::quat_from_wxyz(self.rotation_quaternion(py)?);
        let result = current * rotation;
        self.set_rotation_quaternion(py, &math::quat_to_wxyz(&result))?;
        Ok(())
    }

    fn resize(&self, py: Python, size: [f64; 3]) -> Result<()> {
        let scale = math::vec3_from(self.scale(py)?).component_mul(&math::vec3_from(size));
        self.set_scale(py, &math::vec3_to(&scale))?;
        Ok(())
    }

    fn set_mode(&self, py: Python, mode: Object_mode) -> Result<()> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "mode"), mode.as_py_name())?;
        kwargs.set_item(intern!(py, "toggle"), false)?;
        bpy::ops_call(py, "object", "mode_set", &kwargs)?;
        Ok(())
    }

    fn set_origin(&self, py: Python, r#type: OriginType, center: OriginCenter) -> Result<()> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), r#type)?;
        kwargs.set_item(intern!(py, "center"), center)?;
        bpy::ops_call(py, "object", "origin_set", &kwargs)?;
        Ok(())
    }

    fn force_object_mode(py: Python) -> Result<()> {
        if let Some(object) = Self::from_active(py)? {
            object.set_mode(py, Object_mode::Object)?;
        }
        Ok(())
    }

    fn add_modifier(&self, py: Python, modifier_type: Modifier_type) -> Result<Modifier> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "type"), modifier_type.as_py_name())?;
        bpy::ops_call(py, "object", "modifier_add", &kwargs)?;
        // `object.modifier_add` appends to the active object's stack; the new modifier is the last.
        self.modifiers(py)?
            .iter(py)?
            .pop()
            .ok_or_else(|| BlError::ValueError("modifier_add did not add a modifier".to_string()))
    }

    fn remove_modifier(&self, py: Python, modifier: &Modifier) -> Result<()> {
        self.set_active(py)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
        bpy::ops_call(py, "object", "modifier_remove", &kwargs)?;
        Ok(())
    }

    fn clear_modifiers(&self, py: Python) -> Result<()> {
        self.set_active(py)?;
        for modifier in self.modifiers(py)?.iter(py)? {
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "modifier"), modifier.name(py)?)?;
            bpy::ops_call(py, "object", "modifier_remove", &kwargs)?;
        }
        Ok(())
    }

    fn parent_to(&self, py: Python, parent: &Object, keep_transform: bool) -> Result<()> {
        let child = self.bind(py);
        child.setattr(intern!(py, "parent"), parent.bind(py))?;
        if keep_transform {
            // Keep the world transform: matrix_parent_inverse = parent.matrix_world.inverted().
            let inverse = parent
                .bind(py)
                .getattr(intern!(py, "matrix_world"))?
                .call_method0(intern!(py, "inverted"))?;
            child.setattr(intern!(py, "matrix_parent_inverse"), inverse)?;
        }
        Ok(())
    }

    fn clear_parent(&self, py: Python) -> Result<()> {
        self.bind(py).setattr(intern!(py, "parent"), py.None())?;
        Ok(())
    }

    fn add_constraint(&self, py: Python, constraint_type: Constraint_type) -> Result<Constraint> {
        // No `object.constraint_remove` operator exists, so constraints are managed entirely via
        // the `object.constraints` collection data-API (whose `new` returns the new constraint).
        let constraint = self
            .bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method1(intern!(py, "new"), (constraint_type.as_py_name(),))?;
        Ok(constraint.extract()?)
    }

    fn remove_constraint(&self, py: Python, constraint: &Constraint) -> Result<()> {
        self.bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method1(intern!(py, "remove"), (constraint.bind(py),))?;
        Ok(())
    }

    fn clear_constraints(&self, py: Python) -> Result<()> {
        self.bind(py)
            .getattr(intern!(py, "constraints"))?
            .call_method0(intern!(py, "clear"))?;
        Ok(())
    }
}
