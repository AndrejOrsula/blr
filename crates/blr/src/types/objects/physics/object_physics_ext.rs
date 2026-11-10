use crate::result::Result;
use crate::runtime::SessionAccess;
use blr_sys::bpy::types::{
    ClothSettings, CollisionSettings, FieldSettings, FluidDomainSettings, FluidEffectorSettings,
    FluidFlowSettings, Object, ParticleSystem, RigidBodyConstraint, RigidBodyObject,
    SoftBodySettings,
};

use super::ClothSpec;
use super::CollisionSpec;
use super::FluidDomainSpec;
use super::FluidEffectorSpec;
use super::FluidFlowSpec;
use super::ForceFieldSpec;
use super::ParticleSpec;
use super::RigidBodyConstraintSpec;
use super::RigidBodySpec;
use super::SoftBodySpec;
use super::fluid;
use super::force_field;
use super::particles;
use super::rigid_body;
use super::sim;

/// Enable, read, and remove physics on an [`Object`].
///
pub trait ObjectPhysicsExt {
    /// Enables rigid-body dynamics on this object (ensuring the scene has a rigid-body world) and
    /// applies `spec`.
    ///
    /// If the scene has no world, this operation creates its shared rigid-body world before
    /// adding and configuring the object role. That world cannot be rolled back safely when a
    /// later step fails. In that case the exact newly created object role is rolled back where
    /// possible, the error is [`crate::BlError::PartialMutation`], and the new world remains on
    /// the scene for the caller to inspect or reuse.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `spec` fails [`RigidBodySpec::validate`] or no
    /// scene is in context, and [`crate::BlError::PyError`] when reading the existing rigid body or
    /// the scene's rigid-body world fails. For an existing rigid body, a failed setting write is
    /// returned as [`crate::BlError::PartialMutation`] after the prior settings are restored.
    /// Otherwise a failure of the `rigidbody` operator or its `TempOverride`, a missing or
    /// unexpected new rigid body, or a failed setting write is returned as
    /// [`crate::BlError::PartialMutation`] and the new rigid body is removed; a rigid-body world
    /// created by this call is retained. A failed restore or removal during rollback is reported as
    /// [`crate::BlError::PrimaryAndCleanup`].
    fn enable_rigid_body(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &RigidBodySpec,
    ) -> Result<RigidBodyObject>;
    /// This object's rigid-body settings, or `None` if it is not a rigid body.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading `Object.rigid_body` fails or the value
    /// cannot be extracted as `RigidBodyObject`.
    fn rigid_body_object(&self, access: SessionAccess<'_, '_>) -> Result<Option<RigidBodyObject>>;
    /// Removes rigid-body dynamics from this object.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the current rigid body fails. Once removal
    /// is attempted, a failure of `rigidbody.object_remove` or its `TempOverride`, a failed
    /// post-call probe, or a rigid body that is still present afterwards (including when the object
    /// had none) is returned as [`crate::BlError::PartialMutation`].
    fn remove_rigid_body(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Enables a rigid-body constraint on this object linking `object1` and `object2`, and
    /// applies `spec`.
    ///
    /// If the scene has no world, this operation creates its shared rigid-body world before
    /// adding and configuring the constraint role. That world cannot be rolled back safely when
    /// a later step fails. In that case the exact newly created constraint role is rolled back
    /// where possible, the error is [`crate::BlError::PartialMutation`], and the new world remains
    /// on the scene for the caller to inspect or reuse.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `spec` fails
    /// [`RigidBodyConstraintSpec::validate`] or no scene is in context, and
    /// [`crate::BlError::PyError`] when reading the existing constraint or the scene's rigid-body
    /// world fails. For an existing constraint, a failed setting write is returned as
    /// [`crate::BlError::PartialMutation`] after the prior settings are restored. Otherwise a
    /// failure of the `rigidbody` operator or its `TempOverride`, a missing or unexpected new
    /// constraint, or a failed setting write is returned as [`crate::BlError::PartialMutation`] and
    /// the new constraint is removed; a rigid-body world created by this call is retained. A failed
    /// restore or removal during rollback is reported as [`crate::BlError::PrimaryAndCleanup`].
    fn enable_rigid_body_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &RigidBodyConstraintSpec,
        object1: &Object,
        object2: &Object,
    ) -> Result<RigidBodyConstraint>;
    /// This object's rigid-body constraint, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading `Object.rigid_body_constraint` fails or the
    /// value cannot be extracted as `RigidBodyConstraint`.
    fn rigid_body_constraint_object(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<RigidBodyConstraint>>;
    /// Removes the rigid-body constraint from this object.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the current constraint fails. Once removal
    /// is attempted, a failure of `rigidbody.constraint_remove` or its `TempOverride`, a failed
    /// post-call probe, or a constraint that is still present afterwards (including when the object
    /// had none) is returned as [`crate::BlError::PartialMutation`].
    fn remove_rigid_body_constraint(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Enables a force field on this object and applies `spec`.
    ///
    /// Calls `bpy.ops.object.forcefield_toggle` (via a `TempOverride`) only when Blender has not
    /// allocated the shared `Object.pd` settings yet. A retained, inactive field is reactivated
    /// through its existing settings so a failed reconfiguration can restore its prior role and
    /// values. The receiver-scoped override leaves the caller's selected and active objects
    /// unchanged when its `TempOverride` cleanup succeeds. If Blender's `__exit__` cleanup fails,
    /// that cleanup error is returned or preserved alongside the primary error, and context
    /// restoration is not claimed. Every dispatched allocation failure is a
    /// [`crate::BlError::PartialMutation`], because the operator may have changed Blender state
    /// before returning. If `pd` appears, or a later step fails, the returned error is likewise
    /// partial because Blender retains `Object.pd` after the role is cleared. A transition that
    /// could remove a pre-existing `Surface` modifier is rejected before mutation. Existing
    /// settings, including a texture pointer and empty-display type, are restored on a failed
    /// reconfiguration where Blender permits restoration. A `Surface` shape creates a Blender
    /// `Surface` modifier, which the facade renames `Surface (blr)` (Blender's default name is
    /// `Surface`); the facade records that exact modifier's address and name by document
    /// epoch and object `session_uid`, so clear/change may remove only a modifier this facade
    /// created. Foreign or ambiguous `Surface` modifiers are rejected before mutation, and the
    /// ownership record is invalidated on document, object deletion, and safe modifier removal.
    /// Direct generated or Python writes to field settings or modifier collections bypass this
    /// record; after such a raw mutation, re-enter only after a document transition and fresh
    /// attachment/recovery, or keep the affected object in the raw tier. A `Surface` modifier
    /// added after a raw removal that reuses the removed modifier's address is still rejected
    /// when its name differs, including Blender's default name; one deliberately given the
    /// reserved name at the same address cannot be told apart and is outside the safe guarantee.
    ///
    /// `ForceFieldSpec` with [`crate::types::FieldSettings_type::None`] is rejected before mutation; use
    /// [`ObjectPhysicsExt::clear_force_field`] to disable an existing field.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `spec` fails [`ForceFieldSpec::validate`] or the
    /// transition could remove a foreign or ambiguous `Surface` modifier,
    /// [`crate::BlError::StaleDocument`] when no document is ready for the `Surface` ownership
    /// record, and [`crate::BlError::PyError`] when inspecting the current field or modifiers
    /// fails. Once Blender state is changed, a failed operator, override exit, allocation probe, or
    /// setting write is returned as [`crate::BlError::PartialMutation`], and the prior field
    /// settings and `Surface` modifiers are restored where Blender permits; a failed restore is
    /// reported as [`crate::BlError::PrimaryAndCleanup`].
    fn set_force_field(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &ForceFieldSpec,
    ) -> Result<FieldSettings>;
    /// This object's force-field settings, or `None` if no force field is active.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading `Object.field` or its type fails.
    fn force_field(&self, access: SessionAccess<'_, '_>) -> Result<Option<FieldSettings>>;
    /// Disables the force field by setting its type to `None`.
    ///
    /// The `FieldSettings` object itself remains attached to the object (Blender keeps it)
    /// but the field has no effect until re-enabled. A transition that could remove a foreign or
    /// ambiguous `Surface` modifier is rejected before mutation; a modifier created by this
    /// facade is removed as part of the clear. Setter or post-write status failures are reported
    /// as [`crate::BlError::PartialMutation`].
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when clearing could remove a foreign or ambiguous
    /// `Surface` modifier, [`crate::BlError::StaleDocument`] when no document is ready for the
    /// `Surface` ownership record, and [`crate::BlError::PyError`] when inspecting the current
    /// field or modifiers fails. A failed type write, or a type other than `NONE` afterwards, is
    /// returned as [`crate::BlError::PartialMutation`] after the prior settings are restored; a
    /// failed restore is reported as [`crate::BlError::PrimaryAndCleanup`].
    fn clear_force_field(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Adds a cloth modifier to this object and applies `spec`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `spec` fails [`ClothSpec::validate`]. A failure
    /// while adding the cloth modifier or writing a setting is returned as
    /// [`crate::BlError::PartialMutation`]; other failures after the modifier is added, such as
    /// reading its settings, are returned unchanged. After any such failure the new modifier is
    /// removed, and a failed removal is reported as [`crate::BlError::PrimaryAndCleanup`].
    fn enable_cloth(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &ClothSpec,
    ) -> Result<ClothSettings>;
    /// Returns the cloth settings from the first cloth modifier, or `None` if none exists.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the object's modifiers or the cloth
    /// settings fails, or a `CLOTH` modifier cannot be downcast to `ClothModifier`.
    fn cloth_settings(&self, access: SessionAccess<'_, '_>) -> Result<Option<ClothSettings>>;
    /// Adds a collision modifier to this object and applies `spec`.
    ///
    /// If this creates Blender's first shared `Object.pd` allocation, every dispatched allocator
    /// or settings failure is [`crate::BlError::PartialMutation`]. Removing the modifier retains
    /// an allocated `pd`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `spec` fails [`CollisionSpec::validate`], and
    /// [`crate::BlError::PyError`] when reading `Object.field` or the existing modifiers fails. A
    /// failure while adding the modifier, identifying exactly one new collision modifier, reading
    /// its settings, or writing a setting is returned as [`crate::BlError::PartialMutation`]; the
    /// new modifier is then removed and its settings restored where Blender permits. If this call
    /// created the shared `Object.pd`, that allocation remains. A failed rollback is reported as
    /// [`crate::BlError::PrimaryAndCleanup`].
    fn enable_collision(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &CollisionSpec,
    ) -> Result<CollisionSettings>;
    /// Returns this object's collision settings, or `None` if no collision modifier exists.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the object's modifiers or
    /// `Object.collision` fails.
    fn collision_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<CollisionSettings>>;
    /// Adds a soft-body modifier to this object and applies `spec`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `spec` fails [`SoftBodySpec::validate`]. A
    /// failure while adding the soft-body modifier or writing a setting is returned as
    /// [`crate::BlError::PartialMutation`]; other failures after the modifier is added, such as
    /// missing soft-body settings, are returned unchanged. After any such failure the new modifier
    /// is removed, and a failed removal is reported as [`crate::BlError::PrimaryAndCleanup`].
    fn enable_soft_body(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &SoftBodySpec,
    ) -> Result<SoftBodySettings>;
    /// Returns this object's soft-body settings, or `None` if no soft-body modifier exists.
    ///
    /// Blender stores soft-body settings in the separate `Object.soft` allocation, not the
    /// shared `Object.pd` used by force fields and collision.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the object's modifiers or
    /// `Object.soft_body` fails.
    fn soft_body_settings(&self, access: SessionAccess<'_, '_>)
    -> Result<Option<SoftBodySettings>>;
    /// Adds a fluid modifier to this object, sets it as a domain, and applies `spec`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when numeric fields cannot be represented by Blender's float or signed 32-bit integer storage.
    ///
    /// Python failures while inspecting existing modifiers are returned as
    /// [`crate::BlError::PyError`]. When the object already has a domain fluid modifier, a failed
    /// setting write is returned as [`crate::BlError::PartialMutation`] after the prior settings
    /// are restored; when it has a fluid modifier with another role, the role switch cannot be
    /// undone and every later failure is [`crate::BlError::PartialMutation`]; otherwise a failure
    /// after adding the modifier is [`crate::BlError::PartialMutation`] and the new modifier is
    /// removed. A failed restore or removal during rollback is reported as
    /// [`crate::BlError::PrimaryAndCleanup`].
    fn enable_fluid_domain(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &FluidDomainSpec,
    ) -> Result<FluidDomainSettings>;
    /// Returns the fluid domain settings if this object has a domain fluid modifier, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the object's modifiers, their fluid type,
    /// or the domain settings fails.
    fn fluid_domain_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<FluidDomainSettings>>;
    /// Adds a fluid modifier to this object, sets it as a flow source, and applies `spec`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when numeric fields cannot be represented by Blender's float or signed 32-bit integer storage.
    ///
    /// Python failures while inspecting existing modifiers are returned as
    /// [`crate::BlError::PyError`]. When the object already has a flow fluid modifier, a failed
    /// setting write is returned as [`crate::BlError::PartialMutation`] after the prior settings
    /// are restored; when it has a fluid modifier with another role, the role switch cannot be
    /// undone and every later failure is [`crate::BlError::PartialMutation`]; otherwise a failure
    /// after adding the modifier is [`crate::BlError::PartialMutation`] and the new modifier is
    /// removed. A failed restore or removal during rollback is reported as
    /// [`crate::BlError::PrimaryAndCleanup`].
    fn enable_fluid_flow(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &FluidFlowSpec,
    ) -> Result<FluidFlowSettings>;
    /// Returns the fluid flow settings if this object has a flow fluid modifier, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the object's modifiers, their fluid type,
    /// or the flow settings fails.
    fn fluid_flow_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<FluidFlowSettings>>;
    /// Adds a fluid modifier to this object, sets it as an effector, and applies `spec`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when numeric fields cannot be represented by Blender's float or signed 32-bit integer storage.
    ///
    /// Python failures while inspecting existing modifiers are returned as
    /// [`crate::BlError::PyError`]. When the object already has an effector fluid modifier, a failed
    /// setting write is returned as [`crate::BlError::PartialMutation`] after the prior settings
    /// are restored; when it has a fluid modifier with another role, the role switch cannot be
    /// undone and every later failure is [`crate::BlError::PartialMutation`]; otherwise a failure
    /// after adding the modifier is [`crate::BlError::PartialMutation`] and the new modifier is
    /// removed. A failed restore or removal during rollback is reported as
    /// [`crate::BlError::PrimaryAndCleanup`].
    fn enable_fluid_effector(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &FluidEffectorSpec,
    ) -> Result<FluidEffectorSettings>;
    /// Returns the fluid effector settings if this object has an effector fluid modifier, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the object's modifiers, their fluid type,
    /// or the effector settings fails.
    fn fluid_effector_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<FluidEffectorSettings>>;
    /// Adds a particle system to this object, names it, and applies `spec`.
    ///
    /// Uses `bpy.ops.object.particle_system_add` (via a `TempOverride`), so the
    /// object must be accessible in the scene.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `spec` fails [`ParticleSpec::validate`], and
    /// [`crate::BlError::PyError`] when reading the particle-system collection fails before
    /// dispatch. A failed `object.particle_system_add` call, override exit, or post-call probe, a
    /// result other than exactly one new system, or a failed name or setting write is returned as
    /// [`crate::BlError::PartialMutation`]. The new system is removed and the prior active index
    /// restored where possible; a failed cleanup is reported as
    /// [`crate::BlError::PrimaryAndCleanup`].
    fn add_particle_system(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        spec: &ParticleSpec,
    ) -> Result<ParticleSystem>;
    /// Returns the particle system named `name` on this object, or `None` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::PyError`] when reading the object's particle systems or their
    /// names fails.
    fn particle_system(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<ParticleSystem>>;
    /// Removes a particle system from this object.
    ///
    /// The exact system and its `ParticleSettings` identity must belong to this object. Blender's
    /// active-index selector is then set to that proven system before calling
    /// `bpy.ops.object.particle_system_remove`; names are not used as removal identities.
    ///
    /// # Errors
    ///
    /// Returns [`crate::BlError::ValueError`] when `system` or its settings do not belong to this
    /// object and [`crate::BlError::PyError`] when reading identities fails; errors from building
    /// or entering the receiver-scoped `TempOverride` are returned unchanged. A failed active-index
    /// selection, operator call, or post-call identity check is returned as
    /// [`crate::BlError::PartialMutation`] after the transaction restores the prior active index;
    /// a failed restore is reported as [`crate::BlError::PrimaryAndCleanup`]. A successful removal
    /// keeps Blender's resulting active index. If only the override exit then fails, the error is
    /// [`crate::BlError::PartialMutation`] and the removal and resulting index are kept: nothing is
    /// rolled back.
    fn remove_particle_system(
        &self,
        access: SessionAccess<'_, '_>,
        system: &ParticleSystem,
    ) -> Result<()>;
}

impl ObjectPhysicsExt for Object {
    fn enable_rigid_body(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &RigidBodySpec,
    ) -> Result<RigidBodyObject> {
        rigid_body::enable_rigid_body(self, access, spec)
    }
    fn rigid_body_object(&self, access: SessionAccess<'_, '_>) -> Result<Option<RigidBodyObject>> {
        rigid_body::rigid_body_object(self, access)
    }
    fn remove_rigid_body(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        rigid_body::remove_rigid_body(self, access)
    }
    fn enable_rigid_body_constraint(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &RigidBodyConstraintSpec,
        object1: &Object,
        object2: &Object,
    ) -> Result<RigidBodyConstraint> {
        rigid_body::enable_rigid_body_constraint(self, access, spec, object1, object2)
    }
    fn rigid_body_constraint_object(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<RigidBodyConstraint>> {
        rigid_body::rigid_body_constraint_object(self, access)
    }
    fn remove_rigid_body_constraint(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        rigid_body::remove_rigid_body_constraint(self, access)
    }
    fn set_force_field(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &ForceFieldSpec,
    ) -> Result<FieldSettings> {
        force_field::set_force_field(self, access, spec)
    }
    fn force_field(&self, access: SessionAccess<'_, '_>) -> Result<Option<FieldSettings>> {
        force_field::force_field(self, access)
    }
    fn clear_force_field(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        force_field::clear_force_field(self, access)
    }
    fn enable_cloth(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &ClothSpec,
    ) -> Result<ClothSettings> {
        sim::enable_cloth(self, access, spec)
    }
    fn cloth_settings(&self, access: SessionAccess<'_, '_>) -> Result<Option<ClothSettings>> {
        sim::cloth_settings(self, access)
    }
    fn enable_collision(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &CollisionSpec,
    ) -> Result<CollisionSettings> {
        sim::enable_collision(self, access, spec)
    }
    fn collision_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<CollisionSettings>> {
        sim::collision_settings(self, access)
    }
    fn enable_soft_body(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &SoftBodySpec,
    ) -> Result<SoftBodySettings> {
        sim::enable_soft_body(self, access, spec)
    }
    fn soft_body_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<SoftBodySettings>> {
        sim::soft_body_settings(self, access)
    }
    fn enable_fluid_domain(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &FluidDomainSpec,
    ) -> Result<FluidDomainSettings> {
        fluid::enable_fluid_domain(self, access, spec)
    }
    fn fluid_domain_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<FluidDomainSettings>> {
        fluid::fluid_domain_settings(self, access)
    }
    fn enable_fluid_flow(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &FluidFlowSpec,
    ) -> Result<FluidFlowSettings> {
        fluid::enable_fluid_flow(self, access, spec)
    }
    fn fluid_flow_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<FluidFlowSettings>> {
        fluid::fluid_flow_settings(self, access)
    }
    fn enable_fluid_effector(
        &self,
        access: SessionAccess<'_, '_>,
        spec: &FluidEffectorSpec,
    ) -> Result<FluidEffectorSettings> {
        fluid::enable_fluid_effector(self, access, spec)
    }
    fn fluid_effector_settings(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<Option<FluidEffectorSettings>> {
        fluid::fluid_effector_settings(self, access)
    }
    fn add_particle_system(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
        spec: &ParticleSpec,
    ) -> Result<ParticleSystem> {
        particles::add_particle_system(self, access, name, spec)
    }
    fn particle_system(
        &self,
        access: SessionAccess<'_, '_>,
        name: &str,
    ) -> Result<Option<ParticleSystem>> {
        particles::particle_system(self, access, name)
    }
    fn remove_particle_system(
        &self,
        access: SessionAccess<'_, '_>,
        system: &ParticleSystem,
    ) -> Result<()> {
        particles::remove_particle_system(self, access, system)
    }
}
