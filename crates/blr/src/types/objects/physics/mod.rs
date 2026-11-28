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
//! session.run(|bl| {
//!     let rb = object.enable_rigid_body(bl, &RigidBodySpec::default().mass(2.0))?;
//!     // `mass` is an explicit generated-layer getter.
//!     let py = bl.raw_python();
//!     let _ = rb.mass(py)?;
//!     assert!(object.rigid_body_object(bl)?.is_some());
//!     object.remove_rigid_body(bl)?;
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

pub(crate) use force_field::{
    invalidate_surface_modifier_owner, invalidate_surface_modifier_owner_for_object,
};

#[cfg(test)]
mod validation_tests {
    use super::{
        ClothSpec, CollisionSpec, ForceFieldSpec, ParticleSpec, RigidBodyConstraintSpec,
        RigidBodySpec, SoftBodySpec,
    };
    use blr_sys::bpy::types::FieldSettings_type;

    macro_rules! assert_float_fields_reject {
        ($value:expr; $spec:ident; $($field:ident),+ $(,)?) => {$({
            assert!($spec::default().validate().is_ok(), stringify!($spec));
            let spec = $spec {
                $field: $value,
                ..$spec::default()
            };
            assert!(spec.validate().is_err(), "{} {}", stringify!($field), $value);
        })+};
    }

    #[test]
    fn every_supported_spec_validates_each_configured_float() {
        // NaN is non-finite; 1e39 is finite in f64 but overflows the f32 Blender stores.
        for value in [f64::NAN, 1e39] {
            assert_float_fields_reject!(value; ForceFieldSpec; strength, flow, noise, distance_max, falloff_power);
            assert_float_fields_reject!(value; ParticleSpec; frame_start, frame_end, lifetime, hair_length);
            assert_float_fields_reject!(value; RigidBodySpec; mass, friction, restitution, collision_margin, linear_damping, angular_damping);
            assert_float_fields_reject!(value; RigidBodyConstraintSpec; breaking_threshold);
            assert_float_fields_reject!(value; ClothSpec; mass, air_damping, tension_stiffness, compression_stiffness, shear_stiffness, bending_stiffness, pin_stiffness);
            assert_float_fields_reject!(value; CollisionSpec; damping, thickness_outer, thickness_inner, cloth_friction, stickiness, permeability);
            assert_float_fields_reject!(value; SoftBodySpec; friction, mass, speed, goal_default, goal_spring, pull, push, bend);
        }
    }

    #[test]
    fn force_field_none_kind_is_rejected_as_a_non_enabling_operation() {
        let error = ForceFieldSpec::default()
            .kind(FieldSettings_type::None)
            .validate()
            .expect_err("kind None must not validate");
        assert!(
            error.to_string().contains("use clear_force_field"),
            "{error}"
        );
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "the setters store these binary-exact literals unchanged"
    )]
    fn value_setters_enable_their_flag_and_flag_setters_keep_the_value() {
        let margin = RigidBodySpec::default().collision_margin(0.25);
        assert!(margin.use_margin, "collision margin value enables its flag");
        let margin = margin.use_margin(false);
        assert!(
            !margin.use_margin,
            "collision margin flag setter disables the flag"
        );
        assert_eq!(margin.collision_margin, 0.25);
        assert!(
            RigidBodySpec::default()
                .use_margin(false)
                .collision_margin(0.5)
                .use_margin,
            "setting collision margin enables its flag"
        );

        let breaking = RigidBodyConstraintSpec::default().breaking_threshold(3.0);
        assert!(
            breaking.use_breaking,
            "breaking threshold value enables its flag"
        );
        let breaking = breaking.use_breaking(false);
        assert!(
            !breaking.use_breaking,
            "breaking threshold flag setter disables the flag"
        );
        assert_eq!(breaking.breaking_threshold, 3.0);
        assert!(
            RigidBodyConstraintSpec::default()
                .use_breaking(false)
                .breaking_threshold(4.0)
                .use_breaking,
            "setting breaking threshold enables its flag"
        );

        let distance = ForceFieldSpec::default().distance_max(7.0);
        assert!(
            distance.use_max_distance,
            "distance maximum value enables its flag"
        );
        let distance = distance.use_max_distance(false);
        assert!(
            !distance.use_max_distance,
            "distance maximum flag setter disables the flag"
        );
        assert_eq!(distance.distance_max, 7.0);
        assert!(
            ForceFieldSpec::default()
                .use_max_distance(false)
                .distance_max(8.0)
                .use_max_distance,
            "setting distance maximum enables its flag"
        );
    }

    #[test]
    fn supported_specs_validate_all_configured_integer_fields() {
        for value in [i64::from(i32::MIN), i64::from(i32::MAX)] {
            assert!(
                ForceFieldSpec::default().seed(value).validate().is_ok(),
                "force field seed accepts i32 boundaries"
            );
            assert!(
                ParticleSpec::default().count(value).validate().is_ok(),
                "particle count accepts i32 boundaries"
            );
            assert!(
                ClothSpec::default().quality(value).validate().is_ok(),
                "cloth quality accepts i32 boundaries"
            );
        }
        for value in [
            i64::from(i32::MIN) - 1,
            i64::from(i32::MAX) + 1,
            i64::MIN,
            i64::MAX,
        ] {
            assert!(
                ForceFieldSpec::default().seed(value).validate().is_err(),
                "force field seed rejects values outside i32"
            );
            assert!(
                ParticleSpec::default().count(value).validate().is_err(),
                "particle count rejects values outside i32"
            );
            assert!(
                ClothSpec::default().quality(value).validate().is_err(),
                "cloth quality rejects values outside i32"
            );
        }
        assert!(
            ForceFieldSpec::default().seed(0).validate().is_ok(),
            "force field seed accepts zero"
        );
    }
}
