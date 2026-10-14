//! Live tests for the Blender 5.2 simulation-zone ergonomics: state-item management on the
//! zone's output node, and an end-to-end evaluated-geometry proof that state accumulates across
//! frames.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only nodes_simulation` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::GeometryNodeSetPosition;
    use blr::prelude::*;
    use blr::types::{
        GeometryNodeSimulationOutput, NodeGroupInput, NodeGroupOutput,
        SimulationStateItem_attribute_domain, SocketItemType,
    };
    use blr::{GeometryNodeTree, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn simulation_zone_state_items() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::new(access, "SimZone")?;

            // Zone pairing + typed round-trip back to the output node.
            let node_count = tree.nodes(py)?.len(py)?;
            let link_count = tree.links(py)?.len(py)?;
            let (sim_in, sim_out) = tree.add_simulation_zone(access)?;
            assert_eq!(tree.nodes(py)?.len(py)?, node_count + 2);
            assert_eq!(tree.links(py)?.len(py)?, link_count);
            let paired = sim_in.paired_output_node(access)?;
            assert_eq!(paired.name(py)?, sim_out.name(py)?);

            // Blender creates the simulation output node WITH a default "Geometry" state item
            // (probe-verified on 5.2.0 final) — adding another "Geometry" would dedup to
            // "Geometry.001". Read the default back through the shared vocabulary instead.
            assert_eq!(sim_out.state_items(access)?.len(access)?, 1);
            let geo = sim_out
                .state_items(access)?
                .get(access, 0)?
                .expect("default state item present after zone creation");
            assert_eq!(geo.socket_type(access)?, SocketItemType::Geometry);
            assert_eq!(geo.name(access)?, "Geometry");

            // attribute_domain through the generated enum (sim items have no structure_type).
            // Item-handle validity: `geo` must not be read past this mutation; `vel` is read
            // IMMEDIATELY after its add.
            let vel = sim_out.add_state_item(access, SocketItemType::Vector, "Velocity")?;
            assert_eq!(vel.socket_type(access)?, SocketItemType::Vector);
            vel.set_attribute_domain(access, &SimulationStateItem_attribute_domain::Point)?;
            assert_eq!(
                vel.attribute_domain(access)?,
                SimulationStateItem_attribute_domain::Point
            );

            // `vel` must not be read past this mutation; `age` is read immediately.
            let age = sim_out.add_state_item(access, SocketItemType::Float, "Age")?;
            assert_eq!(age.socket_type(access)?, SocketItemType::Float);
            assert_eq!(sim_out.state_items(access)?.len(access)?, 3);

            // State items materialize as sockets on BOTH zone nodes — the default item's
            // "Geometry" sockets and the added items' "Velocity"/"Age" sockets alike.
            sim_in.output(access, "Geometry")?;
            sim_out.input(access, "Geometry")?;
            sim_in.output(access, "Velocity")?;
            sim_out.input(access, "Velocity")?;
            sim_in.output(access, "Age")?;
            sim_out.input(access, "Age")?;

            // move: "Age" (index 2) to index 0; re-fetch before reading.
            sim_out.move_state_item(access, 2, 0)?;
            let first = sim_out
                .state_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(first.name(access)?, "Age");

            // Handle-free removal, then by-handle removal with a fresh fetch, then clear.
            sim_out.remove_state_item_at(access, 0)?;
            assert_eq!(sim_out.state_items(access)?.len(access)?, 2);
            let fresh = sim_out
                .state_items(access)?
                .get(access, 0)?
                .expect("index 0 present after remove_state_item_at");
            sim_out.remove_state_item(access, &fresh)?;
            assert_eq!(sim_out.state_items(access)?.len(access)?, 1);
            sim_out.clear_state_items(access)?;
            assert_eq!(sim_out.state_items(access)?.len(access)?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone in an isolated Blender process"]
    fn stale_simulation_item_keys_are_rejected_before_item_access() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::new(access, "StaleSimulationKeys")?;
            let (_, sim_out) = tree.add_simulation_zone(access)?;

            let cross_wrapper = sim_out.add_state_item(access, SocketItemType::Float, "cross")?;
            let simulation_name = sim_out.name(access.raw_python())?;
            let fresh_simulation = tree
                .find_node(access, &simulation_name)?
                .downcast::<GeometryNodeSimulationOutput>(access.raw_python())?;
            fresh_simulation.add_state_item(access, SocketItemType::Float, "fresh")?;
            assert!(cross_wrapper.name(access).is_err());

            let stale_after_add = sim_out.add_state_item(access, SocketItemType::Float, "first")?;
            sim_out.add_state_item(access, SocketItemType::Float, "second")?;
            assert!(stale_after_add.name(access).is_err());

            let before_remove = sim_out
                .state_items(access)?
                .get(access, 0)?
                .expect("item exists before remove");
            sim_out.remove_state_item_at(access, 0)?;
            assert!(before_remove.name(access).is_err());

            let before_clear = sim_out.add_state_item(access, SocketItemType::Boolean, "clear")?;
            sim_out.clear_state_items(access)?;
            assert!(before_clear.name(access).is_err());

            sim_out.add_state_item(access, SocketItemType::Float, "left")?;
            sim_out.add_state_item(access, SocketItemType::Float, "right")?;
            let before_move = sim_out
                .state_items(access)?
                .get(access, 0)?
                .expect("item exists before move");
            sim_out.move_state_item(access, 0, 1)?;
            assert!(before_move.name(access).is_err());

            let (_, independent_out) = tree.add_simulation_zone(access)?;
            let current = sim_out
                .state_items(access)?
                .get(access, 0)?
                .expect("simulation item exists");
            independent_out.add_state_item(access, SocketItemType::Vector, "other")?;
            assert!(current.name(access).is_ok());
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn simulation_zone_end_to_end() -> BlResult<()> {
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
            let baseline_depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
            let baseline_max_z =
                cube.with_evaluated_mesh(access, &baseline_depsgraph, false, |access, mesh| {
                    Ok(mesh
                        .positions(access)?
                        .iter()
                        .map(|p| p[2])
                        .fold(f32::NEG_INFINITY, f32::max))
                })?;

            let tree = GeometryNodeTree::new(access, "SimZoneE2E")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(access)?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;

            // Simulation zone whose body offsets positions by +0.5 in Z each step; the zone's
            // default "Geometry" state item (created with the output node) carries the geometry
            // itself, so no add_state_item is needed.
            let (sim_in, sim_out) = tree.add_simulation_zone(access)?;
            let set_pos = tree.add_node::<GeometryNodeSetPosition>(access)?;
            set_pos.set_input(access, "Offset", [0.0, 0.0, 0.5])?;
            tree.link(access, &group_in, "Geometry", &sim_in, "Geometry")?;
            tree.link(access, &sim_in, "Geometry", &set_pos, "Geometry")?;
            tree.link(access, &set_pos, "Geometry", &sim_out, "Geometry")?;
            tree.link(access, &sim_out, "Geometry", &group_out, "Geometry")?;

            cube.add_geometry_nodes(access, &tree)?;

            // Step the scene frame-by-frame (simulation zones accumulate state sequentially, so
            // every intermediate frame must be evaluated — jumping straight to frame 5 would skip
            // the steps in between). Capture the evaluated max-Z at frame 1 and frame 5.
            let scene = blr::bpy::context::scene(py)?.expect("context scene");
            let mut max_z_frame1 = None;
            let mut max_z_frame5 = None;
            for frame in 1..=5 {
                scene.set_frame(access, frame)?;
                // A fresh depsgraph is fetched after every `set_frame` (the baseline one, and any
                // from a prior frame, predate this frame's evaluation).
                let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
                let max_z =
                    cube.with_evaluated_mesh(access, &depsgraph, false, |access, mesh| {
                        Ok(mesh
                            .positions(access)?
                            .iter()
                            .map(|p| p[2])
                            .fold(f32::NEG_INFINITY, f32::max))
                    })?;
                match frame {
                    1 => max_z_frame1 = Some(max_z),
                    5 => max_z_frame5 = Some(max_z),
                    _ => {}
                }
            }
            let max_z_frame1 = max_z_frame1.expect("frame 1 max-Z captured");
            let max_z_frame5 = max_z_frame5.expect("frame 5 max-Z captured");

            // Primary (load-bearing) assertion: simulation state accumulates across steps, so
            // frame 5's max-Z must be strictly greater than frame 1's.
            assert!(
                max_z_frame5 > max_z_frame1,
                "simulation state must accumulate across frames \
                 (frame 1 max-Z {max_z_frame1}, frame 5 max-Z {max_z_frame5})"
            );

            // Stronger check: each step offsets Z by +0.5, so frame N's max-Z should equal
            // baseline + N * step_offset exactly. Kept alongside the monotonic check above per
            // the spec; if a live run shows the simulation's frame indexing differs (e.g. an
            // off-by-one at the zone's first evaluated frame), weaken this to the monotonic
            // assertion only and record the observed values in a comment here.
            let step_offset: f32 = 0.5;
            assert!(
                (max_z_frame1 - (baseline_max_z + step_offset)).abs() < 1e-4,
                "frame 1 max-Z should be baseline + 1x{step_offset} \
                 (baseline {baseline_max_z}, frame 1 {max_z_frame1})"
            );
            assert!(
                (max_z_frame5 - (baseline_max_z + 5.0 * step_offset)).abs() < 1e-4,
                "frame 5 max-Z should be baseline + 5x{step_offset} \
                 (baseline {baseline_max_z}, frame 5 {max_z_frame5})"
            );
            Ok(())
        })
    }
}
