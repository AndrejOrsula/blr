//! Runtime integration for the collection-management (`CollectionExt`) slice: create/link/
//! unlink objects and child collections, scene linking, per-view-layer exclusion, and
//! collection instancing.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded
//! `bpy`; run `bash scripts/run_live_tests.sh --only collections` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::Collection;
    use blr::blr_sys::PyObjectBase;
    use blr::blr_sys::bpy::types::{IDMethods, LayerCollectionMethods, ViewLayerMethods};
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, CollectionExt, MeshGeometryExt, Object,
        Object_mode, ObjectExt, ObjectPrimitivesExt, PrimitiveUvs, bpy,
    };
    use pyo3::intern;
    use pyo3::prelude::Python;
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
    use std::collections::HashSet;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn collection_management_round_trip() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;

            // Create + link into the scene.
            let props = Collection::try_new(access, "Props")?;
            props.link_to_scene(access)?;
            let props_lookup = Collection::try_from_name(access, "Props")?;
            assert!(props_lookup.is_some(), "Props should be found by name");
            let missing_lookup = Collection::try_from_name(access, "Nope")?;
            assert!(
                missing_lookup.is_none(),
                "missing collection lookup should return None"
            );

            // Link an object; assert it appears in the collection's objects.
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            props.link_object(access, &cube)?;
            let n_objects = props.bind(py).getattr(intern!(py, "objects"))?.len()?;
            assert_eq!(n_objects, 1, "expected cube linked into Props");

            // Nest a child collection; assert it appears in children.
            let sub = Collection::try_new(access, "Sub")?;
            props.link_child(access, &sub)?;
            let n_children = props.bind(py).getattr(intern!(py, "children"))?.len()?;
            assert_eq!(n_children, 1, "expected Sub nested under Props");

            // Unlink round-trips.
            props.unlink_object(access, &cube)?;
            assert_eq!(
                props.bind(py).getattr(intern!(py, "objects"))?.len()?,
                0,
                "cube should be unlinked"
            );
            props.unlink_child(access, &sub)?;
            assert_eq!(
                props.bind(py).getattr(intern!(py, "children"))?.len()?,
                0,
                "Sub should be un-nested"
            );

            // Per-view-layer exclusion toggles — assert the LayerCollection.exclude flag actually
            // changes (not just "no panic").
            let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError("test requires an active view layer".to_owned())
            })?;
            // Walk to the Props LayerCollection so we can read back its `exclude` flag.
            let view_layer_root = view_layer
                .bind(py)
                .getattr(intern!(py, "layer_collection"))?;
            let props_layer = view_layer_root
                .getattr(intern!(py, "children"))?
                .get_item("Props")?;

            props.set_excluded(access, &view_layer, true)?;
            let is_excluded: bool = props_layer.getattr(intern!(py, "exclude"))?.extract()?;
            assert!(
                is_excluded,
                "set_excluded(true) must set LayerCollection.exclude"
            );

            props.set_excluded(access, &view_layer, false)?;
            let is_excluded: bool = props_layer.getattr(intern!(py, "exclude"))?.extract()?;
            assert!(
                !is_excluded,
                "set_excluded(false) must clear LayerCollection.exclude"
            );

            // set_excluded on a collection not in the view layer's tree -> ValueError.
            let orphan = Collection::try_new(access, "Orphan")?;
            assert!(
                matches!(
                    orphan.set_excluded(access, &view_layer, true),
                    Err(BlError::ValueError(_))
                ),
                "excluding a collection not in the view layer must be a ValueError"
            );

            // Instance the collection as an object.
            let objects = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "objects"))?;
            let object_count = objects.len()?;
            let instance = Object::try_new_collection_instance(access, &props, [3.0, 0.0, 0.0])?;
            assert_eq!(objects.len()?, object_count + 1);
            let instance_type: String =
                instance.bind(py).getattr(intern!(py, "type"))?.extract()?;
            assert_eq!(instance_type, "EMPTY", "collection instance is an Empty");
            let instance_collection: Collection = instance
                .bind(py)
                .getattr(intern!(py, "instance_collection"))?
                .extract()?;
            assert!(
                instance_collection.bind(py).eq(props.bind(py))?,
                "instance_collection should be Props"
            );

            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn collection_instance_is_immediately_context_visible_and_invalidates_evaluated_mesh()
    -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let collection = Collection::try_new(access, "ImmediateInstance")?;
            collection.link_to_scene(access)?;

            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut held = cube.evaluated_mesh(access, &depsgraph)?;

            let instance =
                Object::try_new_collection_instance(access, &collection, [2.0, 0.0, 0.0])?;
            assert!(
                matches!(
                    held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "collection instance creation must invalidate a held evaluated mesh"
            );
            assert!(
                held.close(access).is_err(),
                "closing an invalidated evaluated mesh must fail"
            );
            // The constructor must synchronize the active view layer before returning. These
            // calls therefore resolve the newly linked object immediately.
            instance.set_active(access)?;
            instance.set_mode(access, Object_mode::Object)?;

            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn safe_unlink_invalidates_mode_context_and_uid_survives_relink_only() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let props = Collection::try_new(access, "ModeUnlinkProps")?;
            props.link_to_scene(access)?;
            let receiver = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let other = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )?;
            props.link_object(access, &receiver)?;
            let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError("test requires an active view layer".to_owned())
            })?;
            let select = |object: &Object, state: bool| -> BlResult<()> {
                let kwargs = PyDict::new(py);
                kwargs.set_item(intern!(py, "state"), state)?;
                kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
                object
                    .bind(py)
                    .call_method(intern!(py, "select_set"), (), Some(&kwargs))?;
                Ok(())
            };
            for selected in bpy::context_manifest::selected_objects(py)? {
                select(&selected, false)?;
            }
            select(&receiver, true)?;
            select(&other, true)?;
            view_layer
                .objects(py)?
                .bind(py)
                .setattr(intern!(py, "active"), other.bind(py))?;
            let receiver_uid = receiver.session_uid(py)?;
            let other_uid = other.session_uid(py)?;

            receiver.set_mode(access, Object_mode::Edit)?;
            // The receiver remains linked through the scene root, so removing it from this
            // secondary collection is a valid safe unlink while Edit mode is active. The safe
            // API must discard the deferred [receiver, other] selection before this relink.
            props.unlink_object(access, &receiver)?;
            props.link_object(access, &receiver)?;
            assert_eq!(
                receiver.session_uid(py)?,
                receiver_uid,
                "safe relinking must retain the receiver's UID"
            );
            receiver.set_mode(access, Object_mode::Object)?;

            let selected_uids = bpy::context_manifest::selected_objects(py)?
                .iter()
                .map(|object| object.session_uid(py).map_err(BlError::from))
                .collect::<BlResult<HashSet<_>>>()?;
            assert_eq!(
                selected_uids,
                HashSet::from([receiver_uid]),
                "unlink/relink must not restore a retained pre-unlink selection"
            );

            other.delete(access)?;
            let replacement = Object::try_new_mesh_primitive_cube(
                access,
                6.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            assert_ne!(
                replacement.session_uid(py)?,
                other_uid,
                "a deleted object and a later object must not share the safe UID"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn safe_unlink_rejects_wrong_collection_and_repeated_unlink() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let owner = Collection::try_new(access, "UnlinkOwner")?;
            let wrong = Collection::try_new(access, "UnlinkWrong")?;
            owner.link_to_scene(access)?;
            wrong.link_to_scene(access)?;
            let object = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            owner.link_object(access, &object)?;

            assert!(
                matches!(
                    wrong.unlink_object(access, &object),
                    Err(BlError::ValueError(message)) if message.contains("not a member")
                ),
                "unlinking an object from the wrong collection must fail"
            );
            assert_eq!(owner.bind(py).getattr("objects")?.len()?, 1);
            assert_eq!(wrong.bind(py).getattr("objects")?.len()?, 0);

            owner.unlink_object(access, &object)?;
            assert!(
                matches!(
                    owner.unlink_object(access, &object),
                    Err(BlError::ValueError(message)) if message.contains("not a member")
                ),
                "repeated object unlink must fail"
            );

            let child = Collection::try_new(access, "UnlinkChild")?;
            let child_wrong = Collection::try_new(access, "UnlinkChildWrong")?;
            owner.link_child(access, &child)?;
            child_wrong.link_to_scene(access)?;
            assert!(
                matches!(
                    child_wrong.unlink_child(access, &child),
                    Err(BlError::ValueError(message)) if message.contains("not a member")
                ),
                "unlinking a child from the wrong collection must fail"
            );
            assert_eq!(owner.bind(py).getattr("children")?.len()?, 1);
            owner.unlink_child(access, &child)?;
            assert!(
                matches!(
                    owner.unlink_child(access, &child),
                    Err(BlError::ValueError(message)) if message.contains("not a member")
                ),
                "repeated child unlink must fail"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn deleting_a_selected_snapshot_reference_discards_the_deferred_context() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let receiver = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let removed = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )?;
            let secondary = Collection::try_new(access, "CrossReferenceSecondary")?;
            secondary.link_to_scene(access)?;
            secondary.link_object(access, &removed)?;

            let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError("test requires an active view layer".to_owned())
            })?;
            for selected in bpy::context_manifest::selected_objects(py)? {
                selected
                    .bind(py)
                    .call_method1(intern!(py, "select_set"), (false,))?;
            }
            receiver
                .bind(py)
                .call_method1(intern!(py, "select_set"), (true,))?;
            removed
                .bind(py)
                .call_method1(intern!(py, "select_set"), (true,))?;
            view_layer
                .objects(py)?
                .bind(py)
                .setattr(intern!(py, "active"), receiver.bind(py))?;

            receiver.set_mode(access, Object_mode::Edit)?;
            // The saved deferred snapshot names `removed` in its selected set. Unlinking that
            // identity while the receiver remains in Edit mode must consume the whole snapshot;
            // an Object-mode exit must not attempt to restore a stale cross-referenced object.
            secondary.unlink_object(access, &removed)?;
            receiver.set_mode(access, Object_mode::Object)?;
            let selected_after_unlink = bpy::context_manifest::selected_objects(py)?
                .iter()
                .map(|object| object.session_uid(py).map_err(BlError::from))
                .collect::<BlResult<HashSet<_>>>()?;
            assert_eq!(
                selected_after_unlink,
                HashSet::from([receiver.session_uid(py)?]),
                "unlinking a selected snapshot reference must not restore it after mode exit"
            );

            // Recreate the same cross-reference and then delete it. Deletion also removes the
            // identity from bpy.data.objects, so the deferred snapshot must be consumed before
            // the surviving receiver exits Edit mode.
            removed
                .bind(py)
                .call_method1(intern!(py, "select_set"), (true,))?;
            receiver.set_active(access)?;
            receiver.set_mode(access, Object_mode::Edit)?;
            removed.delete(access)?;
            receiver.set_mode(access, Object_mode::Object)?;

            let selected_uids = bpy::context_manifest::selected_objects(py)?
                .iter()
                .map(|object| object.session_uid(py).map_err(BlError::from))
                .collect::<BlResult<HashSet<_>>>()?;
            assert_eq!(
                selected_uids,
                HashSet::from([receiver.session_uid(py)?]),
                "deleting a selected snapshot reference must not restore it after mode exit"
            );
            let active = bpy::context_manifest::active_object(py)?
                .ok_or_else(|| BlError::ValueError("receiver lost active context".to_owned()))?;
            assert_eq!(
                active.session_uid(py)?,
                receiver.session_uid(py)?,
                "mode exit must leave the surviving receiver active"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn document_reset_and_open_discard_deferred_mode_context() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let first = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let receiver = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let directory = tempfile::tempdir()?;
            let source = directory.path().join("deferred-context-source.blend");
            first.save(&source)?;

            receiver.set_mode(access, Object_mode::Edit)?;
            // A successful factory load replaces the document while the old receiver is still in
            // Edit mode. The load-pre callback must clear the deferred snapshot before Blender
            // destroys its IDs.
            let _reset = BlendProject::empty(&session)?;
            let fresh_after_reset = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            fresh_after_reset.set_mode(access, Object_mode::Edit)?;
            fresh_after_reset.set_mode(access, Object_mode::Object)?;

            // Repeat the proof across an open transition. A stale pre-open snapshot would reject
            // this fresh receiver before any selection/active mutation.
            let _opened = BlendProject::open(&session, &source)?;
            let fresh_after_open = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
            fresh_after_open.set_mode(access, Object_mode::Edit)?;
            fresh_after_open.set_mode(access, Object_mode::Object)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn collection_exclude_multi_linked() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;

            // A collection linked under two different parents expands to two independent
            // LayerCollection nodes in the view layer, each with its own `exclude` flag.
            let a = Collection::try_new(access, "ParentA")?;
            let b = Collection::try_new(access, "ParentB")?;
            a.link_to_scene(access)?;
            b.link_to_scene(access)?;
            let shared = Collection::try_new(access, "Shared")?;
            a.link_child(access, &shared)?;
            b.link_child(access, &shared)?;

            let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError("test requires an active view layer".to_owned())
            })?;
            // Re-walk from the view layer on every read: setting `.exclude` resyncs the tree, so a
            // freshly fetched wrapper is the robust way to read a specific instance's flag back.
            let read_exclude = |parent: &str| -> BlResult<bool> {
                Ok(view_layer
                    .bind(py)
                    .getattr(intern!(py, "layer_collection"))?
                    .getattr(intern!(py, "children"))?
                    .get_item(parent)?
                    .getattr(intern!(py, "children"))?
                    .get_item("Shared")?
                    .getattr(intern!(py, "exclude"))?
                    .extract()?)
            };

            shared.set_excluded(access, &view_layer, true)?;
            assert!(
                read_exclude("ParentA")?,
                "Shared under ParentA must be excluded"
            );
            assert!(
                read_exclude("ParentB")?,
                "Shared under ParentB must be excluded"
            );

            // Re-including clears every instance too.
            shared.set_excluded(access, &view_layer, false)?;
            assert!(
                !read_exclude("ParentA")?,
                "Shared under ParentA must be re-included"
            );
            assert!(
                !read_exclude("ParentB")?,
                "Shared under ParentB must be re-included"
            );

            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender exclusion scenario reads clearest as one sequence"
    )]
    fn collection_exclusion_discards_deferred_mode_context() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;

            let run_case = |exclude_other: bool| -> BlResult<()> {
                let _blend = BlendProject::empty(&session)?;
                let access = session.access(py)?;
                let receiver = Object::try_new_mesh_primitive_cube(
                    access,
                    1.0,
                    PrimitiveUvs::Generate,
                    [0.0; 3],
                    [0.0; 3],
                    [1.0; 3],
                )?;
                let other = Object::try_new_mesh_primitive_cube(
                    access,
                    1.0,
                    PrimitiveUvs::Generate,
                    [3.0, 0.0, 0.0],
                    [0.0; 3],
                    [1.0; 3],
                )?;
                let previous_context = Collection::try_new(
                    access,
                    if exclude_other {
                        "ExcludedPreviousContext"
                    } else {
                        "VisiblePreviousContext"
                    },
                )?;
                previous_context.link_to_scene(access)?;

                // Keep `other` exclusively in the collection that exclusion will hide. Set up
                // membership before entering Edit Mode so it cannot consume the snapshot under
                // test.
                for collection in other
                    .bind(py)
                    .getattr(intern!(py, "users_collection"))?
                    .try_iter()?
                {
                    let collection = collection?;
                    collection
                        .getattr(intern!(py, "objects"))?
                        .call_method1(intern!(py, "unlink"), (other.bind(py),))?;
                }
                previous_context.link_object(access, &other)?;

                let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                    BlError::ValueError("test requires an active view layer".to_owned())
                })?;
                for selected in bpy::context_manifest::selected_objects(py)? {
                    let kwargs = PyDict::new(py);
                    kwargs.set_item(intern!(py, "state"), false)?;
                    kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
                    selected
                        .bind(py)
                        .call_method(intern!(py, "select_set"), (), Some(&kwargs))?;
                }
                for object in [&receiver, &other] {
                    let kwargs = PyDict::new(py);
                    kwargs.set_item(intern!(py, "state"), true)?;
                    kwargs.set_item(intern!(py, "view_layer"), view_layer.bind(py))?;
                    object
                        .bind(py)
                        .call_method(intern!(py, "select_set"), (), Some(&kwargs))?;
                }
                view_layer
                    .objects(py)?
                    .bind(py)
                    .setattr(intern!(py, "active"), other.bind(py))?;

                let expected_selected =
                    HashSet::from([receiver.session_uid(py)?, other.session_uid(py)?]);
                let expected_active = other.session_uid(py)?;
                let selected_before = bpy::context_manifest::selected_objects(py)?
                    .iter()
                    .map(|object| object.session_uid(py).map_err(BlError::from))
                    .collect::<BlResult<HashSet<_>>>()?;
                assert_eq!(
                    selected_before, expected_selected,
                    "test selection setup differs"
                );
                assert_eq!(
                    bpy::context_manifest::active_object(py)?
                        .ok_or_else(|| BlError::ValueError("no active object".to_owned()))?
                        .session_uid(py)?,
                    expected_active,
                    "test active-object setup differs"
                );

                receiver.set_mode(access, Object_mode::Edit)?;
                if exclude_other {
                    previous_context.set_excluded(access, &view_layer, true)?;
                    receiver.set_mode(access, Object_mode::Object)?;

                    let selected_after = bpy::context_manifest::selected_objects(py)?
                        .iter()
                        .map(|object| object.session_uid(py).map_err(BlError::from))
                        .collect::<BlResult<HashSet<_>>>()?;
                    assert_eq!(
                        selected_after,
                        HashSet::from([receiver.session_uid(py)?]),
                        "mode exit after exclusion must not restore an object outside the view layer"
                    );
                } else {
                    // A normal mode round trip establishes that the saved snapshot is valid and
                    // would restore the other object absent the exclusion mutation.
                    receiver.set_mode(access, Object_mode::Object)?;
                    let selected_after = bpy::context_manifest::selected_objects(py)?
                        .iter()
                        .map(|object| object.session_uid(py).map_err(BlError::from))
                        .collect::<BlResult<HashSet<_>>>()?;
                    assert_eq!(
                        selected_after, expected_selected,
                        "normal mode exit must restore the saved selection"
                    );
                    assert_eq!(
                        bpy::context_manifest::active_object(py)?
                            .ok_or_else(|| BlError::ValueError("no active object".to_owned()))?
                            .session_uid(py)?,
                        expected_active,
                        "normal mode exit must restore the saved active object"
                    );
                }

                Ok(())
            };

            run_case(false)?;
            run_case(true)
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn typed_layer_collection_children_iteration() -> BlResult<()> {
        // Typed read surface: LayerCollection.children as PyCollection<LayerCollection> — len,
        // indexed get, and iteration must agree. Backs `CollectionExt::set_excluded`'s tree walk.
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let props = Collection::try_new(access, "TypedProps")?;
            props.link_to_scene(access)?;

            let view_layer = bpy::context::view_layer(py)?.ok_or_else(|| {
                BlError::ValueError("test requires an active view layer".to_owned())
            })?;
            let root = view_layer.layer_collection(py)?;
            let children = root.children(py)?;
            let n = children.len(py)?;
            assert!(n > 0, "scene root layer collection has at least Props");
            assert!(
                !children.is_empty(py)?,
                "typed layer collection children must not be empty"
            );
            let mut seen = 0usize;
            for child in children.iter(py)? {
                let _name = child.name(py)?; // element is a live typed LayerCollection
                seen += 1;
            }
            assert_eq!(seen, n, "iteration visits exactly len() elements");
            assert!(
                children.get(py, n)?.is_none(),
                "out-of-range indexing is Ok(None)"
            );

            // The converted helper (`set_excluded`, driven by the typed tree walk) still finds
            // and flips exactly the right node.
            props.set_excluded(access, &view_layer, true)?;
            let is_excluded: bool = view_layer
                .bind(py)
                .getattr(intern!(py, "layer_collection"))?
                .getattr(intern!(py, "children"))?
                .get_item("TypedProps")?
                .getattr(intern!(py, "exclude"))?
                .extract()?;
            assert!(is_excluded, "set_excluded(true) must set exclude");
            Ok(())
        })
    }
}
