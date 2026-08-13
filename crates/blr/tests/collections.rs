//! Runtime integration for the collection-management (`CollectionExt`) slice: create/link/
//! unlink objects and child collections, scene linking, per-view-layer exclusion, and
//! collection instancing.
//!
//! Like the other runtime-proof tests this is `#[ignore]`d because it needs a live embedded
//! `bpy`; run it with `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{Collection, Object};
    use pyo3::{intern, prelude::*};

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn collection_management_round_trip() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;

            // Create + link into the scene.
            let props = Collection::new(access, "Props")?;
            props.link_to_scene(access)?;
            assert!(Collection::try_from_name(access, "Props")
                .expect("lookup")
                .is_some());
            assert!(Collection::try_from_name(access, "Nope")
                .expect("lookup miss")
                .is_none());

            // Link an object; assert it appears in the collection's objects.
            let cube =
                Object::new_mesh_primitive_cube(access, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
            props.link_object(access, &cube)?;
            let n_objects = props.bind(py).getattr(intern!(py, "objects"))?.len()?;
            assert_eq!(n_objects, 1, "expected cube linked into Props");

            // Nest a child collection; assert it appears in children.
            let sub = Collection::new(access, "Sub")?;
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
            let view_layer = blr::bpy::context::view_layer(py)?.expect("context view layer");
            // Walk to the Props LayerCollection so we can read back its `exclude` flag.
            let vl_root = view_layer
                .bind(py)
                .getattr(intern!(py, "layer_collection"))?;
            let props_layer = vl_root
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
            let orphan = Collection::new(access, "Orphan")?;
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
            let instance = Object::new_collection_instance(access, &props, [3.0, 0.0, 0.0])?;
            assert_eq!(objects.len()?, object_count + 1);
            let itype: String = instance.bind(py).getattr(intern!(py, "type"))?.extract()?;
            assert_eq!(itype, "EMPTY", "collection instance is an Empty");
            let inst_coll: Collection = instance
                .bind(py)
                .getattr(intern!(py, "instance_collection"))?
                .extract()?;
            assert!(
                inst_coll.bind(py).eq(props.bind(py))?,
                "instance_collection should be Props"
            );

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
            let a = Collection::new(access, "ParentA")?;
            let b = Collection::new(access, "ParentB")?;
            a.link_to_scene(access)?;
            b.link_to_scene(access)?;
            let shared = Collection::new(access, "Shared")?;
            a.link_child(access, &shared)?;
            b.link_child(access, &shared)?;

            let view_layer = blr::bpy::context::view_layer(py)?.expect("context view layer");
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
    fn typed_layer_collection_children_iteration() -> BlResult<()> {
        // Typed read surface: LayerCollection.children as PyCollection<LayerCollection> — len,
        // indexed get, and iteration must agree. Backs `CollectionExt::set_excluded`'s tree walk.
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let access = session.access(py)?;
            let _blend = BlendProject::empty(&session)?;
            let props = Collection::new(access, "TypedProps")?;
            props.link_to_scene(access)?;

            let view_layer = blr::bpy::context::view_layer(py)?.expect("context view layer");
            let root = view_layer.layer_collection(py)?;
            let children = root.children(py)?;
            let n = children.len(py)?;
            assert!(n > 0, "scene root layer collection has at least Props");
            assert!(!children.is_empty(py)?);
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
