//! Physics authoring — enable and configure Blender's simulation systems on an object.
//!
//! Every settings field is already exposed by the generated `*Methods` traits; this
//! module adds the enable/read/remove flow plus spec structs bundling the common
//! settings, each with a fluent builder. Running the simulation (baking, per-frame
//! results) is out of scope — it is operator- and evaluation-driven, and the crate
//! never calls `Depsgraph.update()`.
//!
//! Enabling a rigid-body object or constraint may first create the scene's shared rigid-body
//! world. World creation is an irreversible shared side effect in a composed operation: if a
//! later role or settings step fails, the exact newly created role is rolled back when Blender
//! permits it, the error is [`crate::BlError::PartialMutation`], and the new world is retained.
//!
//! # Example
//!
//! ```no_run
//! use blr::{BlenderSession, Object, ObjectPhysicsExt, RigidBodyObjectMethods, RigidBodySpec};
//! # fn demo(object: Object) -> blr::BlResult<()> {
//! let session = BlenderSession::initialize()?;
//! session.with_python(|access| {
//!     let rb = object.enable_rigid_body(access, &RigidBodySpec::default().mass(2.0))?;
//!     // `mass` is an explicit generated-layer getter.
//!     let py = access.raw_python();
//!     let _ = rb.mass(py)?;
//!     assert!(object.rigid_body_object(access)?.is_some());
//!     object.remove_rigid_body(access)?;
//!     Ok(())
//! })?;
//! # Ok(())
//! # }
//! ```
mod fluid;
mod force_field;
mod numeric;
mod object_physics_ext;
mod particles;
mod rigid_body;
mod sim;
mod transactional;

pub use fluid::{FluidDomainSpec, FluidEffectorSpec, FluidFlowSpec};
pub use force_field::ForceFieldSpec;
pub use object_physics_ext::ObjectPhysicsExt;
pub use particles::ParticleSpec;
pub use rigid_body::{RigidBodyConstraintSpec, RigidBodySpec};
pub use sim::{ClothSpec, CollisionSpec, SoftBodySpec};

#[cfg(test)]
pub(crate) use force_field::document_cache_probe_for_test;

pub(crate) use force_field::clear_document_cache;
pub(crate) use force_field::invalidate_surface_modifier_owner;
pub(crate) use force_field::invalidate_surface_modifier_owner_for_object;

#[cfg(test)]
mod validation_tests {
    use super::{
        ClothSpec, CollisionSpec, ForceFieldSpec, ParticleSpec, RigidBodyConstraintSpec,
        RigidBodySpec, SoftBodySpec,
    };

    macro_rules! assert_float_fields_reject_nan {
        ($spec:ident; $($field:ident),+ $(,)?) => {$({
            let spec = $spec {
                $field: f64::NAN,
                ..$spec::default()
            };
            assert!(spec.validate().is_err(), stringify!($field));
        })+};
    }

    #[test]
    fn every_supported_spec_validates_each_configured_float() {
        assert_float_fields_reject_nan!(ForceFieldSpec; strength, flow, noise, distance_max, falloff_power);
        assert_float_fields_reject_nan!(ParticleSpec; frame_start, frame_end, lifetime, hair_length);
        assert_float_fields_reject_nan!(RigidBodySpec; mass, friction, restitution, collision_margin, linear_damping, angular_damping);
        assert_float_fields_reject_nan!(RigidBodyConstraintSpec; breaking_threshold);
        assert_float_fields_reject_nan!(ClothSpec; mass, air_damping, tension_stiffness, compression_stiffness, shear_stiffness, bending_stiffness, pin_stiffness);
        assert_float_fields_reject_nan!(CollisionSpec; damping, thickness_outer, thickness_inner, cloth_friction, stickiness, permeability);
        assert_float_fields_reject_nan!(SoftBodySpec; friction, mass, speed, goal_default, goal_spring, pull, push, bend);
    }

    #[test]
    fn supported_specs_validate_all_configured_integer_fields() {
        for value in [i64::from(i32::MIN), i64::from(i32::MAX)] {
            assert!(ForceFieldSpec::default().seed(value).validate().is_ok());
            assert!(ParticleSpec::default().count(value).validate().is_ok());
            assert!(ClothSpec::default().quality(value).validate().is_ok());
        }
        for value in [
            i64::from(i32::MIN) - 1,
            i64::from(i32::MAX) + 1,
            i64::MIN,
            i64::MAX,
        ] {
            assert!(ForceFieldSpec::default().seed(value).validate().is_err());
            assert!(ParticleSpec::default().count(value).validate().is_err());
            assert!(ClothSpec::default().quality(value).validate().is_err());
        }
        assert!(ForceFieldSpec::default().seed(0).validate().is_ok());
    }
}
