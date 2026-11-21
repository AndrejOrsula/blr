//! Native Blender instantiation for transport-neutral scene recipes.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use blr_sys::PyObjectBase;
use blr_sys::bpy::types::Object;
use pyo3::intern;
#[cfg(test)]
use pyo3::prelude::Python;
use pyo3::prelude::{Bound, Py, PyAny};
use pyo3::types::PyAnyMethods;

use crate::domain::{MeshRecipe, PrimitivePlacement, SceneRecipe};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::objects::primitives::mesh;
use crate::types::objects::{creation, mesh_geometry, object};
use crate::utils::{python_helpers, transaction};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DatablockWitness {
    pointer: usize,
    session_uid: i64,
}

struct OwnedDatablock {
    raw: Py<PyAny>,
    witness: DatablockWitness,
}

#[derive(Clone, Copy)]
enum MeshCleanupState {
    Unknown,
    Owned,
    Preexisting,
}

fn datablock_witness(value: &Bound<'_, PyAny>) -> Result<DatablockWitness> {
    Ok(DatablockWitness {
        pointer: python_helpers::rna_pointer(value)?,
        session_uid: value
            .getattr(intern!(value.py(), "session_uid"))?
            .extract()?,
    })
}

fn mesh_session_uids(meshes: &Bound<'_, PyAny>) -> Result<BTreeSet<i64>> {
    meshes
        .try_iter()?
        .map(|mesh| {
            Ok(mesh?
                .getattr(intern!(meshes.py(), "session_uid"))?
                .extract()?)
        })
        .collect()
}

fn require_document_epoch(access: SessionAccess<'_, '_>, expected: u64) -> Result<()> {
    access.ensure_document_epoch(expected)
}

fn recipe_primitive_placement(placement: PrimitivePlacement) -> PrimitivePlacement {
    PrimitivePlacement {
        scale: [1.0; 3],
        ..placement
    }
}

fn configure_recipe_object(
    object: &Object,
    recipe: &MeshRecipe,
    access: SessionAccess<'_, '_>,
    document_epoch: u64,
    invalidate_runtime: &(dyn Fn() + Send + Sync),
) -> Result<()> {
    use crate::types::objects::object::ObjectExt;

    if let Err(error) = require_document_epoch(access, document_epoch) {
        invalidate_runtime();
        return Err(error);
    }
    let py = access.checked_python()?;
    let renamed = mesh_geometry::fenced(|| {
        object
            .bind(py)
            .setattr(intern!(py, "name"), recipe.name.as_str())
    });
    let integrity = access.ensure_document_epoch(document_epoch);
    if integrity.is_err() {
        invalidate_runtime();
    }
    python_helpers::finish_with_cleanup(renamed, integrity)?;

    let recolored =
        mesh_geometry::fenced(|| object.bind(py).setattr(intern!(py, "color"), recipe.color));
    let integrity = access.ensure_document_epoch(document_epoch);
    if integrity.is_err() {
        invalidate_runtime();
    }
    python_helpers::finish_with_cleanup(recolored, integrity)?;

    object.resize(access, recipe.placement.scale)?;
    if let Err(error) = access.ensure_document_epoch(document_epoch) {
        invalidate_runtime();
        return Err(error);
    }
    Ok(())
}

impl SceneRecipe {
    /// Instantiates this recipe as fresh Blender mesh objects in insertion order.
    ///
    /// Every recipe's Blender primitive bounds and placement are checked before any object is
    /// created. A later failure attempts reverse-order cleanup of each returned object's exact
    /// object and newly-created mesh IDs. A mesh is removed only after its object is gone and its
    /// user count is zero; otherwise it is preserved and cleanup fails. Cleanup failures are paired
    /// with the primary error and invalidate safe runtime access. Blender may disambiguate
    /// colliding names and truncate names to its datablock name limit; returned objects expose the
    /// names Blender actually assigned. Operator failures before an object is returned retain the
    /// primitive constructor's partial-mutation semantics because that object cannot be identified.
    /// Primitive operators receive recipe location and rotation with unit scale; the requested
    /// recipe scale is applied to each returned object after creation, independent of primitive
    /// kind.
    /// Rollback covers these datablock IDs only; it does not restore ambient selection or mode
    /// state. A document transition prevents cleanup through stale handles and invalidates access.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] before any object is created if a recipe's primitive inputs
    /// or placement fall outside Blender 5.2's operator bounds; Python errors resolving `bpy.data`
    /// and document-epoch failures are also returned before creation. Once Blender may have created
    /// an object, a later failure (a primitive operator, a mesh-identity check, the color write,
    /// resizing, or a document-epoch check reported as [`BlError::StaleDocument`]) is returned as
    /// [`BlError::PartialMutation`] after reverse-order cleanup of the created objects and meshes.
    /// A cleanup failure is paired with the primary error as [`BlError::PrimaryAndCleanup`] and
    /// invalidates safe runtime access.
    pub fn instantiate(&self, access: SessionAccess<'_, '_>) -> Result<Vec<Object>> {
        self.instantiate_with_configure(access, configure_recipe_object)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one rollback plan keeps identity witnesses and cleanup beside each creation step"
    )]
    fn instantiate_with_configure(
        &self,
        access: SessionAccess<'_, '_>,
        mut configure: impl FnMut(
            &Object,
            &MeshRecipe,
            SessionAccess<'_, '_>,
            u64,
            &(dyn Fn() + Send + Sync),
        ) -> Result<()>,
    ) -> Result<Vec<Object>> {
        use crate::types::objects::primitives::ObjectPrimitivesExt;

        for mesh in self.meshes() {
            mesh::preflight_mesh_primitive(mesh.primitive, mesh.placement)?;
        }

        let py = access.checked_python()?;
        let data = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?;
        let objects = data.getattr(intern!(py, "objects"))?;
        let meshes = data.getattr(intern!(py, "meshes"))?;
        let document_epoch = access.temp_override_epoch()?;
        let invalidate_runtime = access.temp_override_poisoner();
        let mut created = Vec::with_capacity(self.len());

        transaction::run("instantiate scene recipe", |runner| {
            for mesh_recipe in self.meshes() {
                require_document_epoch(access, document_epoch)?;
                let existing_mesh_uids = mesh_session_uids(&meshes)?;
                let creation_placement = recipe_primitive_placement(mesh_recipe.placement);
                let object = Object::try_new_mesh_primitive(
                    access,
                    mesh_recipe.primitive,
                    creation_placement,
                )?;

                // The primitive constructor may have committed an object and mesh before it
                // returns. Register one exact cleanup action immediately, before recipe metadata
                // or object scale is applied. The mesh ID is populated after its fresh identity
                // is checked against the pre-operator collection snapshot.
                runner.irreversible_step(|| Ok(()))?;
                if let Err(error) = require_document_epoch(access, document_epoch) {
                    invalidate_runtime();
                    return Err(error);
                }
                let owned_mesh = Rc::new(RefCell::new(None::<OwnedDatablock>));
                let rollback_mesh = Rc::clone(&owned_mesh);
                let mesh_cleanup_state = Rc::new(Cell::new(MeshCleanupState::Unknown));
                let rollback_mesh_cleanup_state = Rc::clone(&mesh_cleanup_state);
                let object_witness = Rc::new(Cell::new(None::<DatablockWitness>));
                let rollback_object_witness = Rc::clone(&object_witness);
                let rollback_object = object.bind(py).as_any().clone().unbind();
                let rollback_objects = &objects;
                let rollback_meshes = &meshes;
                let rollback_invalidate_runtime = &invalidate_runtime;
                runner.register_rollback(move || {
                    let current_epoch = match require_document_epoch(access, document_epoch) {
                        Ok(()) => document_epoch,
                        Err(error) => {
                            rollback_invalidate_runtime();
                            return Err(error);
                        }
                    };
                    let Some(expected_object) = rollback_object_witness.get() else {
                        rollback_invalidate_runtime();
                        return Err(BlError::ValueError(
                            "created object identity was unavailable during rollback".to_owned(),
                        ));
                    };
                    let actual_object = match datablock_witness(rollback_object.bind(py)) {
                        Ok(witness) => witness,
                        Err(error) => {
                            rollback_invalidate_runtime();
                            return Err(error);
                        }
                    };
                    if actual_object != expected_object {
                        rollback_invalidate_runtime();
                        return Err(BlError::ValueError(format!(
                            "created object identity changed before rollback: expected {expected_object:?}, got {actual_object:?}"
                        )));
                    }
                    if let Err(error) =
                        object::invalidate_mode_context_identity(
                            current_epoch,
                            expected_object.session_uid,
                        )
                    {
                        rollback_invalidate_runtime();
                        return Err(error);
                    }
                    if let Err(error) =
                        creation::remove_owned_datablock_for_access(
                            access,
                            document_epoch,
                            py,
                            rollback_objects,
                            &rollback_object,
                        )
                    {
                        rollback_invalidate_runtime();
                        return Err(error);
                    }
                    if let Err(error) = require_document_epoch(access, document_epoch) {
                        rollback_invalidate_runtime();
                        return Err(error);
                    }
                    match rollback_mesh_cleanup_state.get() {
                        MeshCleanupState::Owned => {
                            let Some(mesh) = rollback_mesh.borrow_mut().take() else {
                                rollback_invalidate_runtime();
                                return Err(BlError::ValueError(
                                    "owned primitive mesh handle was unavailable during rollback"
                                        .to_owned(),
                                ));
                            };
                            let actual_mesh = match datablock_witness(mesh.raw.bind(py)) {
                                Ok(witness) => witness,
                                Err(error) => {
                                    rollback_invalidate_runtime();
                                    return Err(error);
                                }
                            };
                            if actual_mesh != mesh.witness {
                                rollback_invalidate_runtime();
                                return Err(BlError::ValueError(format!(
                                    "owned primitive mesh identity changed before rollback: expected {:?}, got {actual_mesh:?}",
                                    mesh.witness
                                )));
                            }
                            let users = match mesh
                                .raw
                                .bind(py)
                                .getattr(intern!(py, "users"))
                                .and_then(|users| users.extract::<usize>())
                            {
                                Ok(users) => users,
                                Err(error) => {
                                    rollback_invalidate_runtime();
                                    return Err(error.into());
                                }
                            };
                            if users != 0 {
                                rollback_invalidate_runtime();
                                return Err(BlError::ValueError(format!(
                                    "owned primitive mesh still has {users} user(s) after its object was removed; preserving the mesh"
                                )));
                            }
                            if let Err(error) =
                                creation::remove_owned_datablock_for_access(
                                    access,
                                    document_epoch,
                                    py,
                                    rollback_meshes,
                                    &mesh.raw,
                                )
                            {
                                rollback_invalidate_runtime();
                                return Err(error);
                            }
                        }
                        MeshCleanupState::Preexisting => {}
                        MeshCleanupState::Unknown => {
                            rollback_invalidate_runtime();
                            return Err(BlError::ValueError(
                                "primitive mesh ownership could not be proven during rollback"
                                    .to_owned(),
                            ));
                        }
                    }
                    Ok(())
                });

                runner.non_restorable_step(|| {
                    if let Err(error) = require_document_epoch(access, document_epoch) {
                        invalidate_runtime();
                        return Err(error);
                    }
                    object_witness.set(Some(datablock_witness(object.bind(py))?));
                    let raw_mesh = object.bind(py).getattr(intern!(py, "data"))?;
                    let witness = datablock_witness(&raw_mesh)?;
                    if existing_mesh_uids.contains(&witness.session_uid) {
                        mesh_cleanup_state.set(MeshCleanupState::Preexisting);
                        return Err(BlError::ValueError(format!(
                            "primitive constructor reused preexisting mesh session_uid {}",
                            witness.session_uid
                        )));
                    }
                    *owned_mesh.borrow_mut() = Some(OwnedDatablock {
                        raw: raw_mesh.unbind(),
                        witness,
                    });
                    mesh_cleanup_state.set(MeshCleanupState::Owned);
                    Ok(())
                })?;

                runner.non_restorable_step(|| {
                    let configured = configure(
                        &object,
                        mesh_recipe,
                        access,
                        document_epoch,
                        invalidate_runtime.as_ref(),
                    );
                    let integrity = require_document_epoch(access, document_epoch);
                    if integrity.is_err() {
                        invalidate_runtime();
                    }
                    python_helpers::finish_with_cleanup(configured, integrity)
                })?;
                created.push(object);
            }
            require_document_epoch(access, document_epoch)?;
            Ok(created)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;

    use pyo3::intern;

    use super::*;
    use crate::prelude::{BlResult, BlendProject, BlenderSession, MeshPrimitive};

    fn two_cubes() -> SceneRecipe {
        let mut recipe = SceneRecipe::new();
        for name in ["rollback-first", "rollback-second"] {
            recipe
                .add(MeshRecipe::new(
                    name,
                    MeshPrimitive::Cube {
                        size: 1.0,
                        calc_uvs: true,
                    },
                ))
                .expect("valid cube recipe");
        }
        recipe
    }

    fn ids(py: Python<'_>, collection: &str) -> BlResult<BTreeSet<i64>> {
        let values = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(collection)?;
        values
            .try_iter()?
            .map(|value| Ok(value?.getattr(intern!(py, "session_uid"))?.extract()?))
            .collect()
    }

    fn contains_name(py: Python<'_>, collection: &str, name: &str) -> BlResult<bool> {
        let values = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(collection)?;
        for value in values.try_iter()? {
            if value?.getattr(intern!(py, "name"))?.extract::<String>()? == name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[test]
    #[ignore = "requires live Blender bpy; run with the native Blender test gate"]
    fn post_creation_failure_rolls_back_returned_objects_and_their_meshes() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let objects_before = ids(py, "objects")?;
            let meshes_before = ids(py, "meshes")?;

            let result = two_cubes().instantiate_with_configure(access, |_, recipe, _, _, _| {
                if recipe.name == "rollback-second" {
                    Err(BlError::ValueError(
                        "injected post-creation failure".to_owned(),
                    ))
                } else {
                    Ok(())
                }
            });
            assert!(
                matches!(result, Err(BlError::PartialMutation { .. })),
                "scene recipe reports partial mutation after post-creation failure"
            );
            assert_eq!(ids(py, "objects")?, objects_before);
            assert_eq!(ids(py, "meshes")?, meshes_before);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires live Blender bpy; run with the native Blender test gate"]
    fn rollback_preserves_mesh_shared_with_a_foreign_object_and_poisons_runtime() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let shared_mesh_uid = Rc::new(Cell::new(None::<i64>));
            let foreign_object_uid = Rc::new(Cell::new(None::<i64>));
            let observed_mesh_uid = Rc::clone(&shared_mesh_uid);
            let observed_object_uid = Rc::clone(&foreign_object_uid);

            let recipe = {
                let mut recipe = SceneRecipe::new();
                recipe
                    .add(MeshRecipe::new(
                        "shared-owner",
                        MeshPrimitive::Cube {
                            size: 1.0,
                            calc_uvs: true,
                        },
                    ))
                    .expect("valid cube recipe");
                recipe
            };
            let result =
                recipe.instantiate_with_configure(access, move |object, _, access, _, _| {
                    let py = access.raw_python();
                    let mesh = object.bind(py).getattr(intern!(py, "data"))?;
                    observed_mesh_uid
                        .set(Some(mesh.getattr(intern!(py, "session_uid"))?.extract()?));
                    let bpy = py.import(intern!(py, "bpy"))?;
                    let foreign = bpy
                        .getattr(intern!(py, "data"))?
                        .getattr(intern!(py, "objects"))?
                        .call_method1(intern!(py, "new"), ("recipe-foreign-user", &mesh))?;
                    bpy.getattr(intern!(py, "context"))?
                        .getattr(intern!(py, "scene"))?
                        .getattr(intern!(py, "collection"))?
                        .getattr(intern!(py, "objects"))?
                        .call_method1(intern!(py, "link"), (&foreign,))?;
                    observed_object_uid.set(Some(
                        foreign.getattr(intern!(py, "session_uid"))?.extract()?,
                    ));
                    Err(BlError::ValueError(
                        "injected shared-mesh failure".to_owned(),
                    ))
                });

            assert!(
                matches!(
                    result,
                    Err(BlError::PrimaryAndCleanup { primary, cleanup })
                        if matches!(primary.as_ref(), BlError::PartialMutation { .. })
                        && matches!(cleanup.as_ref(), BlError::ValueError(message) if message.contains("preserving the mesh"))
                ),
                "scene recipe rollback reports retained shared mesh cleanup failure"
            );
            let retained_mesh_uid = shared_mesh_uid.get().expect("captured mesh UID");
            let retained_object_uid = foreign_object_uid.get().expect("captured object UID");
            assert!(
                ids(py, "meshes")?.contains(&retained_mesh_uid),
                "scene recipe rollback preserves mesh used by foreign object"
            );
            assert!(
                ids(py, "objects")?.contains(&retained_object_uid),
                "scene recipe rollback preserves foreign object"
            );
            assert!(
                contains_name(py, "objects", "recipe-foreign-user")?,
                "scene recipe rollback keeps foreign object linked"
            );
            assert!(
                matches!(session.access(py), Err(BlError::DependencyError(_))),
                "scene recipe rollback failure poisons runtime"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires live Blender bpy; run with the native Blender test gate"]
    fn epoch_change_before_rollback_preserves_new_document_and_invalidates_runtime() -> BlResult<()>
    {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _project = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let recipe = {
                let mut recipe = SceneRecipe::new();
                recipe
                    .add(MeshRecipe::new(
                        "old-document-object",
                        MeshPrimitive::Cube {
                            size: 1.0,
                            calc_uvs: true,
                        },
                    ))
                    .expect("valid cube recipe");
                recipe
            };
            let result = recipe.instantiate_with_configure(
                access,
                |_, _, access, _, _| {
                    let code = CString::new(
                        "import bpy\nbpy.ops.wm.read_factory_settings(use_empty=True)\nbpy.ops.mesh.primitive_cube_add()\nbpy.context.object.name = 'scene-recipe-epoch-sentinel'",
                    )
                    .expect("injected Python source has no NUL");
                    access.raw_python().run(code.as_c_str(), None, None)?;
                    Err(BlError::ValueError("injected document transition".to_owned()))
                },
            );

            // The epoch check after the callback reports the replaced document and invalidates
            // the runtime, so rollback never touches the new document and reports its skip.
            assert!(
                matches!(
                    result,
                    Err(BlError::PrimaryAndCleanup { primary, cleanup })
                        if matches!(
                            primary.as_ref(),
                            BlError::PartialMutation { source, .. }
                                if matches!(
                                    source.as_ref(),
                                    BlError::PrimaryAndCleanup { primary, cleanup }
                                        if matches!(primary.as_ref(), BlError::ValueError(_))
                                        && matches!(cleanup.as_ref(), BlError::StaleDocument { .. })
                                )
                        )
                        && matches!(
                            cleanup.as_ref(),
                            BlError::DependencyError(message) if message.contains("rollback skipped")
                        )
                ),
                "scene recipe reports rollback skipped after document transition"
            );
            assert!(
                contains_name(py, "objects", "scene-recipe-epoch-sentinel")?,
                "scene recipe rollback preserves object in replacement document"
            );
            assert!(
                matches!(session.access(py), Err(BlError::DependencyError(_))),
                "scene recipe document transition invalidates runtime"
            );
            Ok(())
        })
    }
}
