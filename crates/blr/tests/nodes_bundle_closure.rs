//! Live tests for the Blender 5.2 bundle/closure node ergonomics: item management on
//! combine/separate bundle nodes, closure-zone pairing + signature editing, and an end-to-end
//! evaluated-geometry proof.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only nodes_bundle_closure` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::GeometryNodeTree;
    use blr::blr_sys::bpy::types::GeometryNodeSetPosition;
    use blr::prelude::{
        BlResult, BlendProject, BlenderSession, DataLayers, GeometryNodeClosureToListExt,
        NodeClosureOutputExt, NodeCombineBundleExt, NodeEvaluateClosureExt, NodeExt,
        NodeSeparateBundleExt, NodeTreeClosureExt, NodeTreeExt, NodeTreeNewExt, Object,
        PrimitiveUvs, SocketItemType, StructureType, bpy,
    };
    use blr::raw::blr_sys::bpy::types::NodeMethods;
    use blr::types::{
        GeometryNodeClosureToList, NodeClosureOutput, NodeCombineBundle, NodeEvaluateClosure,
        NodeGroupInput, NodeGroupOutput, NodeSeparateBundle,
    };
    use pyo3::Python;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn combine_bundle_items_round_trip() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "Bundles")?;
            let combine = tree.add_node::<NodeCombineBundle>(access)?;

            // Add the first item and read it back IMMEDIATELY, before any further mutation of
            // `bundle_items`: on Blender 5.2, item storage reallocates on every `new`, so a
            // handle returned by an earlier `add_bundle_item` dangles once another item is added (or
            // removed/cleared/moved) on the SAME collection — reading it afterwards can SIGSEGV
            // the process (see the `items` module docs).
            let geo = combine.add_bundle_item(access, SocketItemType::Geometry, "geo")?;

            // Typed read-back through the shared vocabulary.
            assert_eq!(geo.socket_type(access)?, SocketItemType::Geometry);
            assert_eq!(geo.name(access)?, "geo");

            // structure_type through the shared enum + From conversion. Blender narrows the
            // schema's six variants per context at runtime — a NodeCombineBundle geometry item
            // accepts only AUTO/LIST/SINGLE (e.g. DYNAMIC raises TypeError), so use Single here.
            geo.set_structure_type(access, StructureType::Single)?;
            assert_eq!(geo.structure_type(access)?, StructureType::Single);

            // Add the remaining items; `geo` must not be read again past this point.
            combine.add_bundle_item(access, SocketItemType::Float, "scale")?;
            combine.add_bundle_item(access, SocketItemType::Boolean, "flag")?;
            assert_eq!(combine.bundle_items(access)?.len(access)?, 3);

            // The items materialize as node input sockets.
            combine.input(access, "geo")?;
            combine.input(access, "scale")?;

            // move: "flag" from index 2 to 0.
            combine.move_bundle_item(access, 2, 0)?;
            let first = combine
                .bundle_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(first.name(access)?, "flag");

            // remove + clear: re-fetch the item to remove from the collection after the move
            // rather than reusing a handle returned before it (same dangling-reference hazard).
            combine.remove_bundle_item(access, &first)?;
            assert_eq!(combine.bundle_items(access)?.len(access)?, 2);
            combine.clear_bundle_items(access)?;
            assert_eq!(combine.bundle_items(access)?.len(access)?, 0);

            // Separate side: same grammar, items become OUTPUT sockets. A different collection
            // on a different node, so none of this touches `combine`'s (already-cleared) items.
            let separate = tree.add_node::<NodeSeparateBundle>(access)?;
            separate.add_bundle_item(access, SocketItemType::Geometry, "geo")?;
            separate.output(access, "geo")?;

            separate.add_bundle_item(access, SocketItemType::Float, "scale")?;
            separate.add_bundle_item(access, SocketItemType::Boolean, "flag")?;
            assert_eq!(separate.bundle_items(access)?.len(access)?, 3);

            // move: "flag" (index 2) to index 0.
            separate.move_bundle_item(access, 2, 0)?;
            let separate_first = separate
                .bundle_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(separate_first.name(access)?, "flag");

            // remove_bundle_item_at: the handle-free removal path (no live handle needed).
            separate.remove_bundle_item_at(access, 0)?;
            assert_eq!(separate.bundle_items(access)?.len(access)?, 2);
            let separate_remaining = separate
                .bundle_items(access)?
                .get(access, 0)?
                .expect("index 0 present after remove_bundle_item_at");
            assert_eq!(separate_remaining.name(access)?, "geo");

            separate.clear_bundle_items(access)?;
            assert_eq!(separate.bundle_items(access)?.len(access)?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone in an isolated Blender process"]
    fn stale_node_item_keys_are_rejected_before_item_access() -> BlResult<()> {
        use blr::prelude::PyObjectBase;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "StaleKeys")?;
            let combine = tree.add_node::<NodeCombineBundle>(access)?;

            // A second lookup of the same RNA node creates a distinct Python proxy. Mutating
            // through that fresh wrapper must invalidate keys issued through the first wrapper.
            let cross_wrapper = combine.add_bundle_item(access, SocketItemType::Float, "cross")?;
            let combine_name = combine.name(access.raw_python())?;
            let fresh_combine = tree
                .find_node(access, &combine_name)?
                .downcast::<NodeCombineBundle>(access.raw_python())?;
            fresh_combine.add_bundle_item(access, SocketItemType::Float, "fresh")?;
            assert!(
                cross_wrapper.name(access).is_err(),
                "mutation through a fresh wrapper invalidates the old key"
            );

            // add invalidates a key from the same collection, and remove through that stale key
            // is rejected before Blender sees an item pointer.
            let stale_after_add =
                combine.add_bundle_item(access, SocketItemType::Float, "first")?;
            combine.add_bundle_item(access, SocketItemType::Float, "second")?;
            assert!(
                stale_after_add.name(access).is_err(),
                "adding an item invalidates prior keys"
            );
            assert!(
                combine
                    .remove_bundle_item(access, &stale_after_add)
                    .is_err(),
                "removing through a stale key is rejected"
            );

            // remove invalidates a key that was freshly read immediately beforehand.
            let before_remove = combine
                .bundle_items(access)?
                .get(access, 0)?
                .expect("item exists before remove");
            combine.remove_bundle_item_at(access, 0)?;
            assert!(
                before_remove.name(access).is_err(),
                "removing an item invalidates its key"
            );

            // clear invalidates every key in the collection.
            let before_clear = combine.add_bundle_item(access, SocketItemType::Boolean, "clear")?;
            combine.clear_bundle_items(access)?;
            assert!(
                before_clear.name(access).is_err(),
                "clearing items invalidates prior keys"
            );

            // move invalidates keys even though the item count is unchanged.
            combine.add_bundle_item(access, SocketItemType::Float, "left")?;
            combine.add_bundle_item(access, SocketItemType::Float, "right")?;
            let before_move = combine
                .bundle_items(access)?
                .get(access, 0)?
                .expect("item exists before move");
            combine.move_bundle_item(access, 0, 1)?;
            assert!(
                before_move.name(access).is_err(),
                "moving items invalidates prior keys"
            );

            // The same key contract covers closure signatures, call-site items, and list items.
            let (_, closure_output) = tree.add_closure_zone(access)?;
            let cross_wrapper =
                closure_output.add_input_item(access, SocketItemType::Float, "cross")?;
            let closure_name = closure_output.name(access.raw_python())?;
            let fresh_closure = tree
                .find_node(access, &closure_name)?
                .downcast::<NodeClosureOutput>(access.raw_python())?;
            fresh_closure.add_input_item(access, SocketItemType::Float, "fresh")?;
            assert!(
                cross_wrapper.name(access).is_err(),
                "fresh closure wrapper invalidates old keys"
            );
            let stale_closure =
                closure_output.add_input_item(access, SocketItemType::Float, "first")?;
            closure_output.add_input_item(access, SocketItemType::Float, "second")?;
            assert!(
                stale_closure.name(access).is_err(),
                "adding closure inputs invalidates prior keys"
            );
            let evaluate = tree.add_node::<NodeEvaluateClosure>(access)?;
            let stale_call_site =
                evaluate.add_output_item(access, SocketItemType::Float, "first")?;
            evaluate.add_output_item(access, SocketItemType::Float, "second")?;
            assert!(
                stale_call_site.name(access).is_err(),
                "adding call-site outputs invalidates prior keys"
            );
            let to_list = tree.add_node::<GeometryNodeClosureToList>(access)?;
            let stale_list = to_list.add_list_item(access, SocketItemType::Float, "first")?;
            to_list.add_list_item(access, SocketItemType::Float, "second")?;
            assert!(
                stale_list.identifier(access).is_err(),
                "adding list items invalidates prior keys"
            );

            // A different collection has a separate generation: mutating it does not stale the
            // key from `combine`.
            let independent = tree.add_node::<NodeSeparateBundle>(access)?;
            let combine_key = combine
                .bundle_items(access)?
                .get(access, 0)?
                .expect("combine item exists");
            independent.add_bundle_item(access, SocketItemType::Geometry, "other")?;
            assert_eq!(combine_key.name(access)?, "right");
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn closure_zone_pairing() -> BlResult<()> {
        use blr::NodeClosureInputExt;
        use blr::raw::blr_sys::bpy::types::NodeTreeMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "Closures")?;

            // Zone pairing + typed round-trip back to the output node.
            let node_count = tree.nodes(py)?.len(py)?;
            let link_count = tree.links(py)?.len(py)?;
            let (closure_input, closure_output) = tree.add_closure_zone(access)?;
            assert_eq!(tree.nodes(py)?.len(py)?, node_count + 2);
            assert_eq!(tree.links(py)?.len(py)?, link_count);
            let paired = closure_input.paired_output_node(access)?;
            assert_eq!(paired.name(py)?, closure_output.name(py)?);

            // Signature editing lives on the OUTPUT node.
            let geo_in = closure_output.add_input_item(access, SocketItemType::Geometry, "geo")?;
            closure_output.add_output_item(access, SocketItemType::Geometry, "out")?;
            assert_eq!(closure_output.input_items(access)?.len(access)?, 1);
            assert_eq!(closure_output.output_items(access)?.len(access)?, 1);
            assert_eq!(geo_in.socket_type(access)?, SocketItemType::Geometry);
            // Signature items materialize as sockets: the closure's inputs appear on the
            // input node's outputs (inside the zone), the closure socket on the output node.
            closure_input.output(access, "geo")?;
            closure_output.output(access, "Closure")?;

            // Second input item + move/remove_at/clear coverage on `closure_output`'s input_items.
            closure_output.add_input_item(access, SocketItemType::Float, "scale")?;
            assert_eq!(closure_output.input_items(access)?.len(access)?, 2);

            // move: "scale" (index 1) to index 0.
            closure_output.move_input_item(access, 1, 0)?;
            let closure_output_first = closure_output
                .input_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(closure_output_first.name(access)?, "scale");

            // remove_input_item_at: the handle-free removal path (no live handle needed).
            closure_output.remove_input_item_at(access, 0)?;
            assert_eq!(closure_output.input_items(access)?.len(access)?, 1);
            let closure_output_remaining = closure_output
                .input_items(access)?
                .get(access, 0)?
                .expect("index 0 present after remove_input_item_at");
            assert_eq!(closure_output_remaining.name(access)?, "geo");

            closure_output.clear_input_items(access)?;
            assert_eq!(closure_output.input_items(access)?.len(access)?, 0);

            // remove_output_item (by-handle path): re-fetch a live handle immediately before
            // removal rather than reusing `closure_output`'s earlier output-item add — same dangling-
            // reference hazard as the item-collection mutations above.
            let out_item = closure_output
                .output_items(access)?
                .get(access, 0)?
                .expect("output item present before removal");
            closure_output.remove_output_item(access, &out_item)?;
            assert_eq!(closure_output.output_items(access)?.len(access)?, 0);

            // Call-site items on NodeEvaluateClosure mirror the grammar.
            let evaluation = tree.add_node::<NodeEvaluateClosure>(access)?;
            evaluation.add_input_item(access, SocketItemType::Geometry, "geo")?;
            evaluation.add_output_item(access, SocketItemType::Geometry, "out")?;
            assert_eq!(evaluation.input_items(access)?.len(access)?, 1);
            evaluation.input(access, "geo")?;
            evaluation.output(access, "out")?;

            // Second input item + move/remove_at/clear coverage, mirroring closure_output above.
            // The evaluation collection is separate, so closure_output's items are unaffected.
            evaluation.add_input_item(access, SocketItemType::Float, "scale")?;
            assert_eq!(evaluation.input_items(access)?.len(access)?, 2);

            evaluation.move_input_item(access, 1, 0)?;
            let evaluation_first = evaluation
                .input_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(evaluation_first.name(access)?, "scale");

            evaluation.remove_input_item_at(access, 0)?;
            assert_eq!(evaluation.input_items(access)?.len(access)?, 1);

            evaluation.clear_input_items(access)?;
            assert_eq!(evaluation.input_items(access)?.len(access)?, 0);
            evaluation.clear_output_items(access)?;
            assert_eq!(evaluation.output_items(access)?.len(access)?, 0);

            // Closure-to-list items (extra read-only identifier field).
            let to_list = tree.add_node::<GeometryNodeClosureToList>(access)?;
            let list_item = to_list.add_list_item(access, SocketItemType::Float, "value")?;
            let _identifier: i64 = list_item.identifier(access)?;
            assert_eq!(to_list.list_items(access)?.len(access)?, 1);

            // Add two more items, then exercise move/remove_at before the final clear.
            to_list.add_list_item(access, SocketItemType::Int, "count")?;
            to_list.add_list_item(access, SocketItemType::Boolean, "flag")?;
            assert_eq!(to_list.list_items(access)?.len(access)?, 3);

            // move: "flag" (index 2) to index 0.
            to_list.move_list_item(access, 2, 0)?;
            let to_list_first = to_list
                .list_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(to_list_first.name(access)?, "flag");

            // remove_list_item_at: the handle-free removal path (no live handle needed).
            to_list.remove_list_item_at(access, 0)?;
            assert_eq!(to_list.list_items(access)?.len(access)?, 2);

            to_list.clear_list_items(access)?;
            assert_eq!(to_list.list_items(access)?.len(access)?, 0);

            // Nested socket types: closures/bundles nest inside signatures.
            let nested =
                closure_output.add_input_item(access, SocketItemType::Bundle, "payload")?;
            assert_eq!(nested.socket_type(access)?, SocketItemType::Bundle);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn bundle_closure_end_to_end() -> BlResult<()> {
        use blr::prelude::{ObjectExt, ObjectPrimitivesExt};
        use blr::raw::blr_sys::bpy::types::NodeTreeMethods;
        use blr::{MeshGeometryExt, NodeTreeInterfaceExt};

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Baseline: the cube's own max-Z before any geometry-nodes modifier is attached.
            let baseline_depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let baseline_max_z = cube.with_evaluated_mesh(
                access,
                &baseline_depsgraph,
                DataLayers::Minimal,
                |access, mesh| {
                    Ok(mesh
                        .positions(access)?
                        .iter()
                        .map(|p| p[2])
                        .fold(f32::NEG_INFINITY, f32::max))
                },
            )?;

            let tree = GeometryNodeTree::try_new(access, "BundleClosureE2E")?;
            let interface = tree.interface(py)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;

            // Pack the geometry through a bundle round-trip.
            let combine = tree.add_node::<NodeCombineBundle>(access)?;
            combine.add_bundle_item(access, SocketItemType::Geometry, "geo")?;
            let separate = tree.add_node::<NodeSeparateBundle>(access)?;
            separate.add_bundle_item(access, SocketItemType::Geometry, "geo")?;
            tree.link(access, &group_in, "Geometry", &combine, "geo")?;
            tree.link(access, &combine, "Bundle", &separate, "Bundle")?;

            // Closure whose body offsets positions by +1.0 in Z.
            let (closure_input, closure_output) = tree.add_closure_zone(access)?;
            closure_output.add_input_item(access, SocketItemType::Geometry, "geo")?;
            closure_output.add_output_item(access, SocketItemType::Geometry, "out")?;
            let set_pos = tree.add_node::<GeometryNodeSetPosition>(access)?;
            set_pos.set_input(access, "Offset", [0.0, 0.0, 1.0])?;
            tree.link(access, &closure_input, "geo", &set_pos, "Geometry")?;
            tree.link(access, &set_pos, "Geometry", &closure_output, "out")?;

            // Evaluate the closure on the un-bundled geometry.
            let evaluation = tree.add_node::<NodeEvaluateClosure>(access)?;
            evaluation.add_input_item(access, SocketItemType::Geometry, "geo")?;
            evaluation.add_output_item(access, SocketItemType::Geometry, "out")?;
            tree.link(access, &closure_output, "Closure", &evaluation, "Closure")?;
            tree.link(access, &separate, "geo", &evaluation, "geo")?;
            tree.link(access, &evaluation, "out", &group_out, "Geometry")?;

            cube.add_geometry_nodes(access, &tree)?;

            // Derived-value assertion: the closure's Z offset reaches the evaluated mesh. A fresh
            // depsgraph is fetched after the modifier is attached (the baseline one predates it).
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let max_z = cube.with_evaluated_mesh(
                access,
                &depsgraph,
                DataLayers::Minimal,
                |access, mesh| {
                    Ok(mesh
                        .positions(access)?
                        .iter()
                        .map(|p| p[2])
                        .fold(f32::NEG_INFINITY, f32::max))
                },
            )?;
            assert!(
                (max_z - (baseline_max_z + 1.0)).abs() < 1e-5,
                "closure Z offset must reach evaluated geometry \
                 (baseline {baseline_max_z}, evaluated {max_z})"
            );
            Ok(())
        })
    }
}
