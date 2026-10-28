//! Live tests for the Blender geometry-node repeat-zone ergonomics: repeat-item management on the
//! zone's output node, and an end-to-end evaluated-geometry proof that the loop body runs the
//! configured number of iterations.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only nodes_repeat` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::GeometryNodeSetPosition;
    use blr::bpy;
    use blr::project::BlendProject;
    use blr::result::BlResult;
    use blr::runtime::BlenderSession;
    use blr::types::GeometryNodeRepeatOutput;
    use blr::types::GeometryNodeTree;
    use blr::types::NodeGroupInput;
    use blr::types::NodeGroupOutput;
    use blr::types::Object;
    use blr::types::SocketItemType;
    use pyo3::Python;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn repeat_zone_items() -> BlResult<()> {
        use blr::blr_sys::bpy::types::NodeTreeMethods;
        use blr::raw::blr_sys::bpy::types::NodeMethods;
        use blr::types::GeometryNodeRepeatInputExt;
        use blr::types::GeometryNodeRepeatOutputExt;
        use blr::types::NodeExt;
        use blr::types::NodeTreeNewExt;
        use blr::types::NodeTreeRepeatExt;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::new(access, "RepeatZone")?;

            // Zone pairing + typed round-trip back to the output node.
            let node_count = tree.nodes(py)?.len(py)?;
            let link_count = tree.links(py)?.len(py)?;
            let (repeat_in, repeat_out) = tree.add_repeat_zone(access)?;
            assert_eq!(tree.nodes(py)?.len(py)?, node_count + 2);
            assert_eq!(tree.links(py)?.len(py)?, link_count);
            let paired = repeat_in.paired_output_node(access)?;
            assert_eq!(paired.name(py)?, repeat_out.name(py)?);

            // Blender creates the repeat output node WITH a default "Geometry" repeat item
            // (probe-verified on 5.2.0 final) — adding another "Geometry" would dedup to
            // "Geometry.001". Read the default back through the shared vocabulary instead.
            assert_eq!(repeat_out.repeat_items(access)?.len(access)?, 1);
            let geometry_item = repeat_out
                .repeat_items(access)?
                .get(access, 0)?
                .expect("default repeat item present after zone creation");
            assert_eq!(geometry_item.socket_type(access)?, SocketItemType::Geometry);
            assert_eq!(geometry_item.name(access)?, "Geometry");

            // Item-handle validity: `geometry_item` must not be read past this mutation; `fac` is
            // read IMMEDIATELY after its add.
            let fac = repeat_out.add_repeat_item(access, SocketItemType::Float, "Fac")?;
            assert_eq!(fac.socket_type(access)?, SocketItemType::Float);

            // `fac` must not be read past this mutation; `dir` is read immediately.
            let dir = repeat_out.add_repeat_item(access, SocketItemType::Vector, "Dir")?;
            assert_eq!(dir.socket_type(access)?, SocketItemType::Vector);
            assert_eq!(repeat_out.repeat_items(access)?.len(access)?, 3);

            // The loop count is the fixed `Iterations` input socket on the input node, which also
            // exposes the current `Iteration` index as an output socket.
            repeat_in.input(access, "Iterations")?;
            repeat_in.output(access, "Iteration")?;

            // Repeat items materialize as sockets on BOTH zone nodes — the default item's
            // "Geometry" sockets and the added items' "Fac"/"Dir" sockets alike.
            repeat_in.input(access, "Geometry")?;
            repeat_out.output(access, "Geometry")?;
            repeat_in.input(access, "Fac")?;
            repeat_out.output(access, "Fac")?;
            repeat_in.input(access, "Dir")?;
            repeat_out.output(access, "Dir")?;

            // move: "Dir" (index 2) to index 0; re-fetch before reading.
            repeat_out.move_repeat_item(access, 2, 0)?;
            let first = repeat_out
                .repeat_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(first.name(access)?, "Dir");

            // Handle-free removal, then by-handle removal with a fresh fetch, then clear.
            repeat_out.remove_repeat_item_at(access, 0)?;
            assert_eq!(repeat_out.repeat_items(access)?.len(access)?, 2);
            let fresh = repeat_out
                .repeat_items(access)?
                .get(access, 0)?
                .expect("index 0 present after remove_repeat_item_at");
            repeat_out.remove_repeat_item(access, &fresh)?;
            assert_eq!(repeat_out.repeat_items(access)?.len(access)?, 1);
            repeat_out.clear_repeat_items(access)?;
            assert_eq!(repeat_out.repeat_items(access)?.len(access)?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone in an isolated Blender process"]
    fn stale_repeat_item_keys_are_rejected_before_item_access() -> BlResult<()> {
        use blr::blr_sys::PyObjectBase;
        use blr::raw::blr_sys::bpy::types::NodeMethods;

        use blr::types::GeometryNodeRepeatOutputExt;
        use blr::types::NodeTreeExt;
        use blr::types::NodeTreeNewExt;
        use blr::types::NodeTreeRepeatExt;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::new(access, "StaleRepeatKeys")?;
            let (_, repeat_out) = tree.add_repeat_zone(access)?;

            let cross_wrapper =
                repeat_out.add_repeat_item(access, SocketItemType::Float, "cross")?;
            let repeat_name = repeat_out.name(access.raw_python())?;
            let fresh_repeat = tree
                .find_node(access, &repeat_name)?
                .downcast::<GeometryNodeRepeatOutput>(access.raw_python())?;
            fresh_repeat.add_repeat_item(access, SocketItemType::Float, "fresh")?;
            assert!(
                cross_wrapper.name(access).is_err(),
                "an item handle from another wrapper must be rejected after mutation"
            );

            let stale_after_add =
                repeat_out.add_repeat_item(access, SocketItemType::Float, "first")?;
            repeat_out.add_repeat_item(access, SocketItemType::Float, "second")?;
            assert!(
                stale_after_add.name(access).is_err(),
                "adding another item must invalidate the previously fetched handle"
            );

            let before_remove = repeat_out
                .repeat_items(access)?
                .get(access, 0)?
                .expect("item exists before remove");
            repeat_out.remove_repeat_item_at(access, 0)?;
            assert!(
                before_remove.name(access).is_err(),
                "removing an item must invalidate its previously fetched handle"
            );

            let before_clear =
                repeat_out.add_repeat_item(access, SocketItemType::Boolean, "clear")?;
            repeat_out.clear_repeat_items(access)?;
            assert!(
                before_clear.name(access).is_err(),
                "clearing items must invalidate previously fetched handles"
            );

            repeat_out.add_repeat_item(access, SocketItemType::Float, "left")?;
            repeat_out.add_repeat_item(access, SocketItemType::Float, "right")?;
            let before_move = repeat_out
                .repeat_items(access)?
                .get(access, 0)?
                .expect("item exists before move");
            repeat_out.move_repeat_item(access, 0, 1)?;
            assert!(
                before_move.name(access).is_err(),
                "moving an item must invalidate its previously fetched handle"
            );

            let (_, independent_out) = tree.add_repeat_zone(access)?;
            let current = repeat_out
                .repeat_items(access)?
                .get(access, 0)?
                .expect("repeat item exists");
            independent_out.add_repeat_item(access, SocketItemType::Vector, "other")?;
            assert!(
                current.name(access).is_ok(),
                "mutating an independent repeat zone must preserve this item's handle"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn repeat_zone_end_to_end() -> BlResult<()> {
        use blr::blr_sys::bpy::types::NodeTreeMethods;
        use blr::types::MeshGeometryExt;
        use blr::types::NodeExt;
        use blr::types::NodeTreeExt;
        use blr::types::NodeTreeInterfaceExt;
        use blr::types::NodeTreeNewExt;
        use blr::types::NodeTreeRepeatExt;
        use blr::types::ObjectExt;
        use blr::types::ObjectPrimitivesExt;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::new_mesh_primitive_cube(
                access,
                2.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Baseline: the cube's own max-Z before any geometry-nodes modifier is attached.
            let baseline_depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let baseline_max_z =
                cube.with_evaluated_mesh(access, &baseline_depsgraph, false, |access, mesh| {
                    Ok(mesh
                        .positions(access)?
                        .iter()
                        .map(|p| p[2])
                        .fold(f32::NEG_INFINITY, f32::max))
                })?;

            let tree = GeometryNodeTree::new(access, "RepeatZoneE2E")?;
            let interface = tree.interface(py)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;

            // Repeat zone whose body offsets positions by +0.5 in Z per iteration; the zone's
            // default "Geometry" repeat item carries the geometry through the loop. Unlike a
            // simulation zone, a repeat zone runs all iterations at a single evaluation (no frame
            // stepping).
            let (repeat_in, repeat_out) = tree.add_repeat_zone(access)?;
            repeat_in.set_input(access, "Iterations", 4_i64)?;
            let set_pos = tree.add_node::<GeometryNodeSetPosition>(access)?;
            set_pos.set_input(access, "Offset", [0.0, 0.0, 0.5])?;
            tree.link(access, &group_in, "Geometry", &repeat_in, "Geometry")?;
            tree.link(access, &repeat_in, "Geometry", &set_pos, "Geometry")?;
            tree.link(access, &set_pos, "Geometry", &repeat_out, "Geometry")?;
            tree.link(access, &repeat_out, "Geometry", &group_out, "Geometry")?;

            cube.add_geometry_nodes(access, &tree)?;

            // Single evaluated readback: four iterations of +0.5 Z should reach the mesh, so the
            // evaluated max-Z equals baseline + 4 * 0.5 exactly.
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let max_z = cube.with_evaluated_mesh(access, &depsgraph, false, |access, mesh| {
                Ok(mesh
                    .positions(access)?
                    .iter()
                    .map(|p| p[2])
                    .fold(f32::NEG_INFINITY, f32::max))
            })?;

            let iterations = 4.0_f32;
            let step_offset = 0.5_f32;
            assert!(
                (max_z - (baseline_max_z + iterations * step_offset)).abs() < 1e-4,
                "repeat body's per-iteration Z offset must reach evaluated geometry \
                 (baseline {baseline_max_z}, evaluated {max_z}, expected {})",
                baseline_max_z + iterations * step_offset
            );
            Ok(())
        })
    }
}
