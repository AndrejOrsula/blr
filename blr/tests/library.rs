//! Runtime integration for the `.blend` library link/append slice: build a source `.blend`
//! (object/collection/material/node-group), then load each back into a fresh project via the
//! `append_*`/`link_*` methods.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded
//! `bpy`; run it with `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Collection, GeometryNodeTree, Material, Object};
    use pyo3::{intern, prelude::*};
    use tempfile::tempdir;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn library_link_append_round_trip() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempdir()?;
            let src = dir.path().join("assets.blend");

            // --- Build the source .blend: one of each datablock kind, then save. ---
            {
                let project = BlendProject::empty(py)?;
                let obj = Object::new_mesh(py, [0.0; 3], [0.0; 3])?;
                obj.bind(py).setattr(intern!(py, "name"), "Chair")?;

                let coll = Collection::new(py, "Props")?;
                coll.link_to_scene(py)?; // gives the collection a user so it is saved

                // Orphan material/node-group need a fake user to survive save -> reload.
                let mat = Material::new(py, "Steel")?;
                mat.bind(py).setattr(intern!(py, "use_fake_user"), true)?;
                let ng = GeometryNodeTree::new(py, "Geo")?;
                ng.bind(py).setattr(intern!(py, "use_fake_user"), true)?;

                project.save(py, &src)?;
            }

            // --- Fresh project (factory reset wipes the above from the live session). ---
            let project = BlendProject::empty(py)?;

            let objs = project.append_objects(py, &src, &["Chair"])?;
            assert_eq!(objs.len(), 1, "expected one appended object");
            assert_eq!(
                objs[0]
                    .bind(py)
                    .getattr(intern!(py, "name"))?
                    .extract::<String>()?,
                "Chair"
            );

            let colls = project.append_collections(py, &src, &["Props"])?;
            assert_eq!(colls.len(), 1, "expected one appended collection");

            // Link variant (referenced rather than copied).
            let mats = project.link_materials(py, &src, &["Steel"])?;
            assert_eq!(mats.len(), 1, "expected one linked material");

            let ngs = project.append_node_groups(py, &src, &["Geo"])?;
            assert_eq!(ngs.len(), 1, "expected one appended node group");

            // A missing name is a ValueError.
            assert!(
                matches!(
                    project.append_objects(py, &src, &["Nope"]),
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
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let dir = tempdir()?;
            let src = dir.path().join("datablocks.blend");

            // Build a minimal source .blend with one mesh object and one material.
            {
                let project = BlendProject::empty(py)?;
                let obj = Object::new_mesh(py, [0.0; 3], [0.0; 3])?;
                obj.bind(py).setattr(intern!(py, "name"), "Prop")?;
                let mat = Material::new(py, "Paint")?;
                mat.bind(py).setattr(intern!(py, "use_fake_user"), true)?;
                project.save(py, &src)?;
            }

            let project = BlendProject::empty(py)?;

            // append_objects must return real Object datablocks, not Python name-strings.
            // If the pre-fix bug regresses, IDMethods::name would error (strings have no `name`
            // attribute) or return an unexpected value.
            let objs = project.append_objects(py, &src, &["Prop"])?;
            assert_eq!(
                objs.len(),
                1,
                "append_objects: expected one datablock in the Vec"
            );
            assert_eq!(
                objs[0].name(py)?,
                "Prop",
                "append_objects: element must be a real Object datablock, not a name-string"
            );

            // link_materials must likewise return real Material datablocks.
            let mats = project.link_materials(py, &src, &["Paint"])?;
            assert_eq!(
                mats.len(),
                1,
                "link_materials: expected one datablock in the Vec"
            );
            assert_eq!(
                mats[0].name(py)?,
                "Paint",
                "link_materials: element must be a real Material datablock, not a name-string"
            );

            Ok(())
        })
    }
}
