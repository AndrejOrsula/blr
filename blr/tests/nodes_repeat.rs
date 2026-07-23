//! Live tests for the Blender geometry-node repeat-zone ergonomics: repeat-item management on the
//! zone's output node, and an end-to-end evaluated-geometry proof that the loop body runs the
//! configured number of iterations.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `cargo test -p blr -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::GeometryNodeSetPosition;
    use blr::prelude::*;
    use blr::types::{NodeGroupInput, NodeGroupOutput, SocketItemType};
    use blr::{GeometryNodeTree, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn repeat_zone_items() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let tree = GeometryNodeTree::new(py, "RepeatZone")?;

            // Zone pairing + typed round-trip back to the output node.
            let (repeat_in, repeat_out) = tree.add_repeat_zone(py)?;
            let paired = repeat_in.paired_output_node(py)?;
            assert_eq!(paired.name(py)?, repeat_out.name(py)?);

            // Blender creates the repeat output node WITH a default "Geometry" repeat item
            // (probe-verified on 5.2.0 final) — adding another "Geometry" would dedup to
            // "Geometry.001". Read the default back through the shared vocabulary instead.
            assert_eq!(repeat_out.repeat_items(py)?.len(py)?, 1);
            let geo = repeat_out
                .repeat_items(py)?
                .get(py, 0)?
                .expect("default repeat item present after zone creation");
            assert_eq!(
                SocketItemType::from(geo.socket_type(py)?),
                SocketItemType::Geometry
            );
            assert_eq!(geo.name(py)?, "Geometry");

            // Item-handle validity: `geo` must not be read past this mutation; `fac` is read
            // IMMEDIATELY after its add.
            let fac = repeat_out.add_repeat_item(py, SocketItemType::Float, "Fac")?;
            assert_eq!(
                SocketItemType::from(fac.socket_type(py)?),
                SocketItemType::Float
            );

            // `fac` must not be read past this mutation; `dir` is read immediately.
            let dir = repeat_out.add_repeat_item(py, SocketItemType::Vector, "Dir")?;
            assert_eq!(
                SocketItemType::from(dir.socket_type(py)?),
                SocketItemType::Vector
            );
            assert_eq!(repeat_out.repeat_items(py)?.len(py)?, 3);

            // The loop count is the fixed `Iterations` input socket on the input node, which also
            // exposes the current `Iteration` index as an output socket.
            repeat_in.input(py, "Iterations")?;
            repeat_in.output(py, "Iteration")?;

            // Repeat items materialize as sockets on BOTH zone nodes — the default item's
            // "Geometry" sockets and the added items' "Fac"/"Dir" sockets alike.
            repeat_in.input(py, "Geometry")?;
            repeat_out.output(py, "Geometry")?;
            repeat_in.input(py, "Fac")?;
            repeat_out.output(py, "Fac")?;
            repeat_in.input(py, "Dir")?;
            repeat_out.output(py, "Dir")?;

            // move: "Dir" (index 2) to index 0; re-fetch before reading.
            repeat_out.move_repeat_item(py, 2, 0)?;
            let first = repeat_out
                .repeat_items(py)?
                .get(py, 0)?
                .expect("index 0 present after move");
            assert_eq!(first.name(py)?, "Dir");

            // Handle-free removal, then by-handle removal with a fresh fetch, then clear.
            repeat_out.remove_repeat_item_at(py, 0)?;
            assert_eq!(repeat_out.repeat_items(py)?.len(py)?, 2);
            let fresh = repeat_out
                .repeat_items(py)?
                .get(py, 0)?
                .expect("index 0 present after remove_repeat_item_at");
            repeat_out.remove_repeat_item(py, &fresh)?;
            assert_eq!(repeat_out.repeat_items(py)?.len(py)?, 1);
            repeat_out.clear_repeat_items(py)?;
            assert_eq!(repeat_out.repeat_items(py)?.len(py)?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn repeat_zone_end_to_end() -> BlResult<()> {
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

            let tree = GeometryNodeTree::new(py, "RepeatZoneE2E")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            let group_in = tree.add_node::<NodeGroupInput>(py)?;
            let group_out = tree.add_node::<NodeGroupOutput>(py)?;

            // Repeat zone whose body offsets positions by +0.5 in Z per iteration; the zone's
            // default "Geometry" repeat item carries the geometry through the loop. Unlike a
            // simulation zone, a repeat zone runs all iterations at a single evaluation (no frame
            // stepping).
            let (repeat_in, repeat_out) = tree.add_repeat_zone(py)?;
            repeat_in.set_input(py, "Iterations", 4_i64)?;
            let set_pos = tree.add_node::<GeometryNodeSetPosition>(py)?;
            set_pos.set_input(py, "Offset", [0.0, 0.0, 0.5])?;
            tree.link(py, &group_in, "Geometry", &repeat_in, "Geometry")?;
            tree.link(py, &repeat_in, "Geometry", &set_pos, "Geometry")?;
            tree.link(py, &set_pos, "Geometry", &repeat_out, "Geometry")?;
            tree.link(py, &repeat_out, "Geometry", &group_out, "Geometry")?;

            cube.add_geometry_nodes(py, &tree)?;

            // Single evaluated readback: four iterations of +0.5 Z should reach the mesh, so the
            // evaluated max-Z equals baseline + 4 * 0.5 exactly.
            let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
            let max_z = cube.with_evaluated_mesh(py, &depsgraph, false, |py, mesh| {
                Ok(mesh
                    .positions(py)?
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
