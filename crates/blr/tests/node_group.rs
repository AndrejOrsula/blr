//! Runtime integration for the nested-node-group slice: instance a reusable group inside another
//! tree via the type-safe `add_group`, and confirm the instance exposes the sub-group interface.
//!
//! `#[ignore]`d because it needs a live embedded `bpy`; run with
//! `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::{
        GeometryNodeExtrudeMesh, GeometryNodeGroup, NodeGroupInput, NodeGroupOutput,
        ShaderNodeGroup,
    };
    use blr::prelude::*;
    use blr::{GeometryNodeTree, NodeSocketFloat, ShaderNodeTree};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn nested_geometry_and_shader_groups() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;

            // Reusable sub-group: Geometry in/out + a Scale float input driving an extrude.
            let sub = GeometryNodeTree::new(py, "Sub")?;
            let iface = sub.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            iface.add_input::<NodeSocketFloat>(py, "Scale")?;
            let sub_in = sub.add_node::<NodeGroupInput>(py)?;
            let sub_out = sub.add_node::<NodeGroupOutput>(py)?;
            let extrude = sub.add_node::<GeometryNodeExtrudeMesh>(py)?;
            sub.link(py, &sub_in, "Geometry", &extrude, "Mesh")?;
            sub.link(py, &sub_in, "Scale", &extrude, "Offset Scale")?;
            sub.link(py, &extrude, "Mesh", &sub_out, "Geometry")?;

            // Main tree instances the sub-group (type-safe: &GeometryNodeTree required).
            let main = GeometryNodeTree::new(py, "Main")?;
            let main_iface = main.interface(py)?.expect("node tree interface");
            main_iface.add_geometry_io(py)?;
            let main_in = main.add_node::<NodeGroupInput>(py)?;
            let main_out = main.add_node::<NodeGroupOutput>(py)?;
            let group = main.add_group::<GeometryNodeGroup>(py, &sub)?;

            // The instance exposes the sub-group interface sockets by name.
            group.input(py, "Geometry")?;
            group.output(py, "Geometry")?;
            // Set the exposed Scale default, then wire the instance into the main graph.
            group.set_input(py, "Scale", 2.5)?;
            let scale_back: f64 = group
                .input(py, "Scale")?
                .downcast::<NodeSocketFloat>(py)?
                .default_value(py)?;
            assert!(
                (scale_back - 2.5).abs() < 1e-6,
                "exposed Scale default round-trip (got {scale_back})"
            );
            main.link(py, &main_in, "Geometry", &group, "Geometry")?;
            main.link(py, &group, "Geometry", &main_out, "Geometry")?;

            // Shader group instance: exposes its own interface too.
            let shader_sub = ShaderNodeTree::new(py, "ShaderSub")?;
            let shader_iface = shader_sub.interface(py)?.expect("node tree interface");
            shader_iface.add_input::<NodeSocketFloat>(py, "Fac")?;
            shader_iface.add_output::<blr::blr_sys::bpy::types::NodeSocketColor>(py, "Color")?;
            let shader_main = ShaderNodeTree::new(py, "ShaderMain")?;
            let shader_group = shader_main.add_group::<ShaderNodeGroup>(py, &shader_sub)?;
            shader_group.input(py, "Fac")?;
            shader_group.output(py, "Color")?;
            Ok(())
        })
    }
}
