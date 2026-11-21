//! Runtime integration for the `.blend` library link/append slice: build a source `.blend`
//! (object/collection/material/node-group), then load each back into a fresh project via the
//! `append_*`/`link_*` methods.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded
//! `bpy`; run `bash scripts/run_live_tests.sh --only library` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::{BlResult, BlendProject, BlenderSession, ObjectExt, PyObjectBase};
    use blr::{BlError, Collection, GeometryNodeTree, Material, MaterialExt, Object};
    use pyo3::types::PyAnyMethods;
    use pyo3::{Python, intern};
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    type DataSnapshot = BTreeMap<String, BTreeSet<usize>>;

    #[expect(dead_code, reason = "compile-only check; the function is never called")]
    fn owned_name_slices_compile(project: &BlendProject, path: &Path, names: &[String]) {
        let _ = project.append_objects(path, names);
        let _ = project.link_objects(path, names);
        let _ = project.append_collections(path, names);
        let _ = project.link_collections(path, names);
        let _ = project.append_materials(path, names);
        let _ = project.link_materials(path, names);
        let _ = project.append_node_groups(path, names);
        let _ = project.link_node_groups(path, names);
    }

    fn snapshot_data(py: Python<'_>) -> BlResult<DataSnapshot> {
        use pyo3::types::{PyStringMethods, PyTypeMethods};

        let data = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?;
        let names: Vec<String> = py
            .import(intern!(py, "builtins"))?
            .getattr(intern!(py, "dir"))?
            .call1((&data,))?
            .extract()?;
        let mut snapshot = BTreeMap::new();
        for name in names {
            let collection = data.getattr(name.as_str())?;
            let type_object = collection.get_type();
            let type_name = type_object.name()?.to_string_lossy().into_owned();
            if !type_name.starts_with("bpy_prop_collection") || name == "all_ids" {
                continue;
            }
            let mut ids = BTreeSet::new();
            for item in collection.try_iter()? {
                let item = item?;
                ids.insert(
                    item.call_method0(intern!(py, "as_pointer"))?
                        .extract::<usize>()?,
                );
            }
            snapshot.insert(name, ids);
        }
        Ok(snapshot)
    }

    fn snapshot_delta(before: &DataSnapshot, after: &DataSnapshot) -> DataSnapshot {
        assert_eq!(
            before.keys().collect::<Vec<_>>(),
            after.keys().collect::<Vec<_>>()
        );
        before
            .iter()
            .map(|(name, before_ids)| {
                let after_ids = &after[name];
                assert!(
                    before_ids.is_subset(after_ids),
                    "library load removed pre-existing {name} datablocks"
                );
                (
                    name.clone(),
                    after_ids.difference(before_ids).copied().collect(),
                )
            })
            .collect()
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn library_link_append_round_trip() -> BlResult<()> {
        use blr::{CollectionExt, NodeTreeNewExt};

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("assets.blend");

            // --- Build the source .blend: one of each datablock kind, then save. ---
            {
                let session = BlenderSession::from_attached(py)?;
                let access = session.access(py)?;
                let project = BlendProject::empty(&session)?;
                let obj = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
                obj.bind(py).setattr(intern!(py, "name"), "Chair")?;

                let coll = Collection::try_new(access, "Props")?;
                coll.link_to_scene(access)?; // gives the collection a user so it is saved

                // Orphan material/node-group need a fake user to survive save -> reload.
                let mat = Material::try_new(access, "Steel")?;
                mat.bind(py).setattr(intern!(py, "use_fake_user"), true)?;
                let ng = GeometryNodeTree::try_new(access, "Geo")?;
                ng.bind(py).setattr(intern!(py, "use_fake_user"), true)?;

                project.save(&src)?;
            }

            // --- Fresh project (factory reset wipes the above from the live session). ---
            let session = BlenderSession::from_attached(py)?;
            let project = BlendProject::empty(&session)?;

            let owned_object_names = vec![String::from("Chair")];
            let objects = project.append_objects(&src, &owned_object_names)?;
            assert_eq!(objects.len(), 1, "expected one appended object");
            assert_eq!(
                objects[0]
                    .bind(py)
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                "Chair"
            );

            let collections = project.append_collections(&src, &["Props"])?;
            assert_eq!(collections.len(), 1, "expected one appended collection");

            // Link variant (referenced rather than copied).
            let owned_material_names = vec![String::from("Steel")];
            let materials = project.link_materials(&src, &owned_material_names)?;
            assert_eq!(materials.len(), 1, "expected one linked material");

            let node_groups = project.append_node_groups(&src, &["Geo"])?;
            assert_eq!(node_groups.len(), 1, "expected one appended node group");

            // A missing name is a ValueError.
            assert!(
                matches!(
                    project.append_objects(&src, &["Nope"]),
                    Err(BlError::ValueError(_))
                ),
                "requesting a name absent from the source file must be a ValueError"
            );

            Ok(())
        })
    }

    /// Regression test for the `load_ids` bug: before the fix, `Vec<T>` was extracted from
    /// `data_to` *before* `__exit__` committed the load, so elements were still Python
    /// name-strings rather than loaded datablock instances.  After the fix the extraction happens
    /// after `__exit__`, so each element must be a real typed datablock.
    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn load_ids_returns_datablocks_not_strings() -> BlResult<()> {
        use blr::prelude::IDMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("datablocks.blend");

            // Build a minimal source .blend with one mesh object and one material.
            {
                let session = BlenderSession::from_attached(py)?;
                let access = session.access(py)?;
                let project = BlendProject::empty(&session)?;
                let obj = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
                obj.bind(py).setattr(intern!(py, "name"), "Prop")?;
                let mat = Material::try_new(access, "Paint")?;
                mat.bind(py).setattr(intern!(py, "use_fake_user"), true)?;
                project.save(&src)?;
            }

            let session = BlenderSession::from_attached(py)?;
            let project = BlendProject::empty(&session)?;

            // append_objects must return real Object datablocks, not Python name-strings.
            // If the pre-fix bug regresses, IDMethods::name would error (strings have no `name`
            // attribute) or return an unexpected value.
            let objects = project.append_objects(&src, &["Prop"])?;
            assert_eq!(
                objects.len(),
                1,
                "append_objects: expected one datablock in the Vec"
            );
            assert_eq!(
                objects[0].name(py)?,
                "Prop",
                "append_objects: element must be a real Object datablock, not a name-string"
            );

            // link_materials must likewise return real Material datablocks.
            let materials = project.link_materials(&src, &["Paint"])?;
            assert_eq!(
                materials.len(),
                1,
                "link_materials: expected one datablock in the Vec"
            );
            assert_eq!(
                materials[0].name(py)?,
                "Paint",
                "link_materials: element must be a real Material datablock, not a name-string"
            );

            Ok(())
        })
    }

    /// A library load may add dependencies beyond the requested collection.  Compare every
    /// `bpy.data` RNA identity set so the public result proves the exact object/mesh/library (and
    /// material/library) delta rather than checking only the requested return vector.
    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn library_load_reports_exact_bpy_data_identity_deltas() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("identity-deltas.blend");

            {
                let session = BlenderSession::from_attached(py)?;
                let access = session.access(py)?;
                let project = BlendProject::empty(&session)?;
                let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
                object
                    .bind(py)
                    .setattr(intern!(py, "name"), "DeltaObject")?;
                let material = Material::try_new(access, "DeltaMaterial")?;
                material
                    .bind(py)
                    .setattr(intern!(py, "use_fake_user"), true)?;
                project.save(&src)?;
            }

            let session = BlenderSession::from_attached(py)?;
            let project = BlendProject::empty(&session)?;

            let before_objects = snapshot_data(py)?;
            let objects = project.append_objects(&src, &["DeltaObject"])?;
            assert_eq!(objects.len(), 1);
            let object_pointer = objects[0]
                .bind(py)
                .call_method0(intern!(py, "as_pointer"))?
                .extract::<usize>()?;
            let mesh_pointer = objects[0]
                .bind(py)
                .getattr(intern!(py, "data"))?
                .call_method0(intern!(py, "as_pointer"))?
                .extract::<usize>()?;
            let after_objects = snapshot_data(py)?;
            let object_delta = snapshot_delta(&before_objects, &after_objects);
            assert_eq!(object_delta["objects"], BTreeSet::from([object_pointer]));
            assert_eq!(object_delta["meshes"], BTreeSet::from([mesh_pointer]));
            assert_eq!(object_delta["libraries"].len(), 1);
            for (name, ids) in &object_delta {
                if name != "objects" && name != "meshes" && name != "libraries" {
                    assert!(ids.is_empty(), "unexpected {name} delta: {ids:?}");
                }
            }

            let before_materials = after_objects;
            let materials = project.link_materials(&src, &["DeltaMaterial"])?;
            assert_eq!(materials.len(), 1);
            let material_pointer = materials[0]
                .bind(py)
                .call_method0(intern!(py, "as_pointer"))?
                .extract::<usize>()?;
            let after_materials = snapshot_data(py)?;
            let material_delta = snapshot_delta(&before_materials, &after_materials);
            assert_eq!(
                material_delta["materials"],
                BTreeSet::from([material_pointer])
            );
            for (name, ids) in &material_delta {
                if name != "materials" {
                    assert!(ids.is_empty(), "unexpected {name} delta: {ids:?}");
                }
            }

            let before_missing = after_materials;
            assert!(
                matches!(
                    project.append_objects(&src, &["MissingDeltaObject"]),
                    Err(BlError::ValueError(_))
                ),
                "append_objects with an absent borrowed name must return ValueError"
            );
            let after_missing = snapshot_data(py)?;
            assert_eq!(before_missing, after_missing);

            let owned_missing = vec![String::from("MissingOwnedDeltaObject")];
            assert!(
                matches!(
                    project.append_objects(&src, &owned_missing),
                    Err(BlError::ValueError(_))
                ),
                "append_objects with an absent owned name must return ValueError"
            );
            assert_eq!(after_missing, snapshot_data(py)?);
            Ok(())
        })
    }

    /// Saves one object named `name` to `path` from a fresh project.
    fn save_single_object(py: Python<'_>, path: &Path, name: &str) -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let project = BlendProject::empty(&session)?;
        let object = Object::try_new_mesh(access, [0.0; 3], [0.0; 3])?;
        object.bind(py).setattr(intern!(py, "name"), name)?;
        project.save(path)?;
        Ok(())
    }

    /// Registers a `blend_import_post` handler that replaces the document with an empty home file,
    /// so the replacement happens inside the library context's `__exit__`.
    fn reload_home_file_on_import(py: Python<'_>) -> BlResult<()> {
        py.run(
            c"import bpy\n\ndef _blr_reload_home(*_args):\n    bpy.ops.wm.read_homefile(use_empty=True)\n\nbpy.app.handlers.blend_import_post.append(_blr_reload_home)\n",
            None,
            None,
        )?;
        Ok(())
    }

    /// A document replaced inside `__exit__` while a temporary override is open
    /// terminally invalidates the runtime, so the committed load must report a partial mutation
    /// rather than return handles or touch the invalid runtime.
    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn library_load_invalidated_inside_exit_reports_partial_mutation() -> BlResult<()> {
        use blr::TempOverride;
        use pyo3::types::PyDict;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("invalidated-in-exit.blend");
            save_single_object(py, &src, "ExitInvalidated")?;

            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let project = BlendProject::empty(&session)?;
            reload_home_file_on_import(py)?;
            let result = TempOverride::with(access, &PyDict::new(py), |_| {
                project.append_objects(&src, &["ExitInvalidated"])
            });
            let error = result.expect_err("a load invalidated inside __exit__ must fail");
            // The load's own cleanup and the override's close each fail on the invalid runtime and
            // wrap the primary error; the innermost primary is the load's committed step.
            let mut primary = &error;
            while let BlError::PrimaryAndCleanup {
                primary: inner,
                cleanup,
            } = primary
            {
                assert!(
                    matches!(cleanup.as_ref(), BlError::DependencyError(_)),
                    "cleanup must fail only on the invalid runtime, got {error:?}"
                );
                primary = inner.as_ref();
            }
            let BlError::PartialMutation {
                completed_steps: 1,
                source,
                ..
            } = primary
            else {
                panic!("expected a one-step partial mutation, got {error:?}");
            };
            assert!(
                matches!(source.as_ref(), BlError::DependencyError(_)),
                "the partial mutation must be caused by the invalid runtime, got {error:?}"
            );
            assert!(
                session.access(py).is_err(),
                "the runtime must stay terminally invalid"
            );
            Ok(())
        })
    }

    /// The same document replacement without an open override leaves the runtime live; the load
    /// reports the stale document instead of handing back handles the replacement freed.
    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn library_load_with_document_replaced_inside_exit_reports_stale_document() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("replaced-in-exit.blend");
            save_single_object(py, &src, "ExitReplaced")?;

            let session = BlenderSession::from_attached(py)?;
            let project = BlendProject::empty(&session)?;
            reload_home_file_on_import(py)?;
            let result = project.append_objects(&src, &["ExitReplaced"]);
            assert!(
                matches!(result, Err(BlError::StaleDocument { .. })),
                "expected a stale-document error, got {result:?}"
            );
            Ok(())
        })
    }
}
