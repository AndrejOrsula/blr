//! Live tests for the Blender 5.2 bundle/closure node ergonomics: item management on
//! combine/separate bundle nodes, closure-zone pairing + signature editing, and an end-to-end
//! evaluated-geometry proof.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `cargo test -p blr -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::GeometryNodeSetPosition;
    use blr::prelude::*;
    use blr::types::{
        GeometryNodeClosureToList, NodeCombineBundle, NodeEvaluateClosure, NodeGroupInput,
        NodeGroupOutput, NodeSeparateBundle, SocketItemType, StructureType,
    };
    use blr::{GeometryNodeTree, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn combine_bundle_items_round_trip() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let tree = GeometryNodeTree::new(py, "Bundles")?;
            let combine = tree.add_node::<NodeCombineBundle>(py)?;

            // Add the first item and read it back IMMEDIATELY, before any further mutation of
            // `bundle_items`: on Blender 5.2, item storage reallocates on every `new`, so a
            // handle returned by an earlier `add_bundle_item` dangles once another item is added (or
            // removed/cleared/moved) on the SAME collection — reading it afterwards can SIGSEGV
            // the process (see the `items` module docs).
            let geo = combine.add_bundle_item(py, SocketItemType::Geometry, "geo")?;

            // Typed read-back through the shared vocabulary.
            assert_eq!(
                SocketItemType::from(geo.socket_type(py)?),
                SocketItemType::Geometry
            );
            assert_eq!(geo.name(py)?, "geo");

            // structure_type through the shared enum + From conversion. Blender narrows the
            // schema's six variants per context at runtime — a NodeCombineBundle geometry item
            // accepts only AUTO/LIST/SINGLE (e.g. DYNAMIC raises TypeError), so use Single here.
            geo.set_structure_type(py, &StructureType::Single.into())?;
            assert_eq!(
                StructureType::from(geo.structure_type(py)?),
                StructureType::Single
            );

            // Add the remaining items; `geo` must not be read again past this point.
            combine.add_bundle_item(py, SocketItemType::Float, "scale")?;
            combine.add_bundle_item(py, SocketItemType::Boolean, "flag")?;
            assert_eq!(combine.bundle_items(py)?.len(py)?, 3);

            // The items materialize as node input sockets.
            combine.input(py, "geo")?;
            combine.input(py, "scale")?;

            // move: "flag" from index 2 to 0.
            combine.move_bundle_item(py, 2, 0)?;
            let first = combine
                .bundle_items(py)?
                .get(py, 0)?
                .expect("index 0 present after move");
            assert_eq!(first.name(py)?, "flag");

            // remove + clear: re-fetch the item to remove from the collection after the move
            // rather than reusing a handle returned before it (same dangling-reference hazard).
            combine.remove_bundle_item(py, &first)?;
            assert_eq!(combine.bundle_items(py)?.len(py)?, 2);
            combine.clear_bundle_items(py)?;
            assert_eq!(combine.bundle_items(py)?.len(py)?, 0);

            // Separate side: same grammar, items become OUTPUT sockets. A different collection
            // on a different node, so none of this touches `combine`'s (already-cleared) items.
            let separate = tree.add_node::<NodeSeparateBundle>(py)?;
            separate.add_bundle_item(py, SocketItemType::Geometry, "geo")?;
            separate.output(py, "geo")?;

            separate.add_bundle_item(py, SocketItemType::Float, "scale")?;
            separate.add_bundle_item(py, SocketItemType::Boolean, "flag")?;
            assert_eq!(separate.bundle_items(py)?.len(py)?, 3);

            // move: "flag" (index 2) to index 0.
            separate.move_bundle_item(py, 2, 0)?;
            let sep_first = separate
                .bundle_items(py)?
                .get(py, 0)?
                .expect("index 0 present after move");
            assert_eq!(sep_first.name(py)?, "flag");

            // remove_bundle_item_at: the handle-free removal path (no live handle needed).
            separate.remove_bundle_item_at(py, 0)?;
            assert_eq!(separate.bundle_items(py)?.len(py)?, 2);
            let sep_remaining = separate
                .bundle_items(py)?
                .get(py, 0)?
                .expect("index 0 present after remove_bundle_item_at");
            assert_eq!(sep_remaining.name(py)?, "geo");

            separate.clear_bundle_items(py)?;
            assert_eq!(separate.bundle_items(py)?.len(py)?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn closure_zone_pairing() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let tree = GeometryNodeTree::new(py, "Closures")?;

            // Zone pairing + typed round-trip back to the output node.
            let (cin, cout) = tree.add_closure_zone(py)?;
            let paired = cin.paired_output_node(py)?;
            assert_eq!(paired.name(py)?, cout.name(py)?);

            // Signature editing lives on the OUTPUT node.
            let geo_in = cout.add_input_item(py, SocketItemType::Geometry, "geo")?;
            cout.add_output_item(py, SocketItemType::Geometry, "out")?;
            assert_eq!(cout.input_items(py)?.len(py)?, 1);
            assert_eq!(cout.output_items(py)?.len(py)?, 1);
            assert_eq!(
                SocketItemType::from(geo_in.socket_type(py)?),
                SocketItemType::Geometry
            );
            // Signature items materialize as sockets: the closure's inputs appear on the
            // input node's outputs (inside the zone), the closure socket on the output node.
            cin.output(py, "geo")?;
            cout.output(py, "Closure")?;

            // Second input item + move/remove_at/clear coverage on `cout`'s input_items.
            cout.add_input_item(py, SocketItemType::Float, "scale")?;
            assert_eq!(cout.input_items(py)?.len(py)?, 2);

            // move: "scale" (index 1) to index 0.
            cout.move_input_item(py, 1, 0)?;
            let cout_in_first = cout
                .input_items(py)?
                .get(py, 0)?
                .expect("index 0 present after move");
            assert_eq!(cout_in_first.name(py)?, "scale");

            // remove_input_item_at: the handle-free removal path (no live handle needed).
            cout.remove_input_item_at(py, 0)?;
            assert_eq!(cout.input_items(py)?.len(py)?, 1);
            let cout_in_remaining = cout
                .input_items(py)?
                .get(py, 0)?
                .expect("index 0 present after remove_input_item_at");
            assert_eq!(cout_in_remaining.name(py)?, "geo");

            cout.clear_input_items(py)?;
            assert_eq!(cout.input_items(py)?.len(py)?, 0);

            // remove_output_item (by-handle path): re-fetch a live handle immediately before
            // removal rather than reusing `cout`'s earlier output-item add — same dangling-
            // reference hazard as the item-collection mutations above.
            let out_item = cout
                .output_items(py)?
                .get(py, 0)?
                .expect("output item present before removal");
            cout.remove_output_item(py, &out_item)?;
            assert_eq!(cout.output_items(py)?.len(py)?, 0);

            // Call-site items on NodeEvaluateClosure mirror the grammar.
            let eval = tree.add_node::<NodeEvaluateClosure>(py)?;
            eval.add_input_item(py, SocketItemType::Geometry, "geo")?;
            eval.add_output_item(py, SocketItemType::Geometry, "out")?;
            assert_eq!(eval.input_items(py)?.len(py)?, 1);
            eval.input(py, "geo")?;
            eval.output(py, "out")?;

            // Second input item + move/remove_at/clear coverage, mirroring the `cout` section
            // above (a different node/collection, so none of this touches `cout`'s items).
            eval.add_input_item(py, SocketItemType::Float, "scale")?;
            assert_eq!(eval.input_items(py)?.len(py)?, 2);

            eval.move_input_item(py, 1, 0)?;
            let eval_in_first = eval
                .input_items(py)?
                .get(py, 0)?
                .expect("index 0 present after move");
            assert_eq!(eval_in_first.name(py)?, "scale");

            eval.remove_input_item_at(py, 0)?;
            assert_eq!(eval.input_items(py)?.len(py)?, 1);

            eval.clear_input_items(py)?;
            assert_eq!(eval.input_items(py)?.len(py)?, 0);
            eval.clear_output_items(py)?;
            assert_eq!(eval.output_items(py)?.len(py)?, 0);

            // Closure-to-list items (extra read-only identifier field).
            let to_list = tree.add_node::<GeometryNodeClosureToList>(py)?;
            let li = to_list.add_list_item(py, SocketItemType::Float, "value")?;
            let _identifier: i64 = li.identifier(py)?;
            assert_eq!(to_list.list_items(py)?.len(py)?, 1);

            // Add two more items, then exercise move/remove_at before the final clear.
            to_list.add_list_item(py, SocketItemType::Int, "count")?;
            to_list.add_list_item(py, SocketItemType::Boolean, "flag")?;
            assert_eq!(to_list.list_items(py)?.len(py)?, 3);

            // move: "flag" (index 2) to index 0.
            to_list.move_list_item(py, 2, 0)?;
            let to_list_first = to_list
                .list_items(py)?
                .get(py, 0)?
                .expect("index 0 present after move");
            assert_eq!(to_list_first.name(py)?, "flag");

            // remove_list_item_at: the handle-free removal path (no live handle needed).
            to_list.remove_list_item_at(py, 0)?;
            assert_eq!(to_list.list_items(py)?.len(py)?, 2);

            to_list.clear_list_items(py)?;
            assert_eq!(to_list.list_items(py)?.len(py)?, 0);

            // Nested socket types: closures/bundles nest inside signatures.
            let nested = cout.add_input_item(py, SocketItemType::Bundle, "payload")?;
            assert_eq!(
                SocketItemType::from(nested.socket_type(py)?),
                SocketItemType::Bundle
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn bundle_closure_end_to_end() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let cube = Object::new_mesh_primitive_cube(
                py,
                2.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Baseline: the cube's own max-Z before any geometry-nodes modifier is attached.
            let baseline_depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
            let baseline_max_z =
                cube.with_evaluated_mesh(py, &baseline_depsgraph, false, |py, mesh| {
                    Ok(mesh
                        .positions(py)?
                        .iter()
                        .map(|p| p[2])
                        .fold(f32::NEG_INFINITY, f32::max))
                })?;

            let tree = GeometryNodeTree::new(py, "BundleClosureE2E")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            let group_in = tree.add_node::<NodeGroupInput>(py)?;
            let group_out = tree.add_node::<NodeGroupOutput>(py)?;

            // Pack the geometry through a bundle round-trip.
            let combine = tree.add_node::<NodeCombineBundle>(py)?;
            combine.add_bundle_item(py, SocketItemType::Geometry, "geo")?;
            let separate = tree.add_node::<NodeSeparateBundle>(py)?;
            separate.add_bundle_item(py, SocketItemType::Geometry, "geo")?;
            tree.link(py, &group_in, "Geometry", &combine, "geo")?;
            tree.link(py, &combine, "Bundle", &separate, "Bundle")?;

            // Closure whose body offsets positions by +1.0 in Z.
            let (cin, cout) = tree.add_closure_zone(py)?;
            cout.add_input_item(py, SocketItemType::Geometry, "geo")?;
            cout.add_output_item(py, SocketItemType::Geometry, "out")?;
            let set_pos = tree.add_node::<GeometryNodeSetPosition>(py)?;
            set_pos.set_input(py, "Offset", [0.0, 0.0, 1.0])?;
            tree.link(py, &cin, "geo", &set_pos, "Geometry")?;
            tree.link(py, &set_pos, "Geometry", &cout, "out")?;

            // Evaluate the closure on the un-bundled geometry.
            let eval = tree.add_node::<NodeEvaluateClosure>(py)?;
            eval.add_input_item(py, SocketItemType::Geometry, "geo")?;
            eval.add_output_item(py, SocketItemType::Geometry, "out")?;
            tree.link(py, &cout, "Closure", &eval, "Closure")?;
            tree.link(py, &separate, "geo", &eval, "geo")?;
            tree.link(py, &eval, "out", &group_out, "Geometry")?;

            cube.add_geometry_nodes(py, &tree)?;

            // Derived-value assertion: the closure's Z offset reaches the evaluated mesh. A fresh
            // depsgraph is fetched after the modifier is attached (the baseline one predates it).
            let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
            let max_z = cube.with_evaluated_mesh(py, &depsgraph, false, |py, mesh| {
                Ok(mesh
                    .positions(py)?
                    .iter()
                    .map(|p| p[2])
                    .fold(f32::NEG_INFINITY, f32::max))
            })?;
            assert!(
                (max_z - (baseline_max_z + 1.0)).abs() < 1e-5,
                "closure Z offset must reach evaluated geometry \
                 (baseline {baseline_max_z}, evaluated {max_z})"
            );
            Ok(())
        })
    }
}
