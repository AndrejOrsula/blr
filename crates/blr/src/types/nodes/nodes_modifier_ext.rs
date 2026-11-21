//! [`NodesModifierExt`]: a Geometry Nodes modifier's group-interface inputs, bakes and simulation
//! caches.

use blr_sys::PyObjectBase;
use blr_sys::bpy::types::NodesModifier;
use pyo3::exceptions::PyAttributeError;
use pyo3::intern;
use pyo3::prelude::{Bound, FromPyObject, IntoPyObject, Py, PyAny, PyErr, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyList};

use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use crate::types::TempOverride;
use crate::utils::{python_helpers, transaction};

// Re-exported (publicly) so callers can name the bake config enums without reaching into `blr_sys`,
// matching the crate's other config-enum re-exports.
use crate::types::objects::mesh_geometry;
pub use blr_sys::bpy::types::{
    NodesModifier_bake_target, NodesModifierBake_bake_mode, NodesModifierBake_bake_target,
};

/// Identity of one INPUT socket in a node-group interface.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InterfaceInputIdentity {
    name: String,
    identifier: String,
    socket_type: String,
}

/// Raw, validated shape of one interface item. Panels intentionally omit socket-only fields.
#[derive(Clone, Debug, Default)]
struct InterfaceItemShape {
    item_type: Option<String>,
    in_out: Option<String>,
    name: Option<String>,
    identifier: Option<String>,
    socket_type: Option<String>,
}

fn parse_interface_item(
    index: usize,
    shape: InterfaceItemShape,
) -> Result<Option<InterfaceInputIdentity>> {
    let item_type = shape.item_type.ok_or_else(|| {
        BlError::TypeError(format!(
            "geometry-nodes modifier interface item {index} is missing `item_type`"
        ))
    })?;

    match item_type.as_str() {
        // Panels are part of items_tree but do not describe modifier inputs.
        "PANEL" => Ok(None),
        "SOCKET" => {
            let in_out = shape.in_out.ok_or_else(|| {
                BlError::TypeError(format!(
                    "geometry-nodes modifier interface socket {index} is missing `in_out`"
                ))
            })?;
            let name = shape.name.ok_or_else(|| {
                BlError::TypeError(format!(
                    "geometry-nodes modifier interface socket {index} is missing `name`"
                ))
            })?;
            let identifier = shape.identifier.ok_or_else(|| {
                BlError::TypeError(format!(
                    "geometry-nodes modifier interface socket {index} is missing `identifier`"
                ))
            })?;
            let socket_type = shape.socket_type.ok_or_else(|| {
                BlError::TypeError(format!(
                    "geometry-nodes modifier interface socket {index} is missing `bl_socket_idname`"
                ))
            })?;
            if name.is_empty() {
                return Err(BlError::ValueError(format!(
                    "geometry-nodes modifier interface socket {index} has an empty `name`"
                )));
            }
            if identifier.is_empty() {
                return Err(BlError::ValueError(format!(
                    "geometry-nodes modifier interface socket {index} has an empty `identifier`"
                )));
            }
            if socket_type.is_empty() {
                return Err(BlError::ValueError(format!(
                    "geometry-nodes modifier interface socket {index} has an empty `bl_socket_idname`"
                )));
            }
            match in_out.as_str() {
                // The modifier exposes only INPUT sockets; OUTPUT entries remain valid interface
                // items but cannot be addressed through modifier.properties.inputs.
                "OUTPUT" => Ok(None),
                "INPUT" => Ok(Some(InterfaceInputIdentity {
                    name,
                    identifier,
                    socket_type,
                })),
                other => Err(BlError::ValueError(format!(
                    "geometry-nodes modifier interface socket {index} has invalid `in_out` {other:?}; expected `INPUT` or `OUTPUT`"
                ))),
            }
        }
        other => Err(BlError::ValueError(format!(
            "geometry-nodes modifier interface item {index} has invalid `item_type` {other:?}; expected `SOCKET` or `PANEL`"
        ))),
    }
}

/// Selects an interface identity. A NAME match always wins over an identifier match, and the
/// `items_tree` order is authoritative for duplicate names. This is deliberate: querying the
/// runtime property group first would let inherited attributes such as `name` shadow a socket.
fn select_interface_input<'a>(
    key: &str,
    inputs: &'a [InterfaceInputIdentity],
) -> Result<&'a InterfaceInputIdentity> {
    inputs
        .iter()
        .find(|input| input.name == key)
        .or_else(|| inputs.iter().find(|input| input.identifier == key))
        .ok_or_else(|| {
            let available = inputs
                .iter()
                .map(|input| format!("{} ({})", input.name, input.identifier))
                .collect::<Vec<_>>();
            BlError::ValueError(format!(
                "geometry-nodes modifier has no input {key:?} (available: {available:?})"
            ))
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModifierInputSocketMode {
    /// Runtime property exposes `value` and a VALUE-only `type` enum.
    ValueOnly,
    /// Runtime property exposes `value`, `type`, and `attribute_name`.
    ValueOrAttribute,
}

/// The modifier setter's pinned Blender 5.2 contract is:
///
/// * `NodeSocketFloat*`, `NodeSocketInt*` (scalar forms), `NodeSocketVector*`,
///   `NodeSocketColor`, `NodeSocketRotation`, and `NodeSocketBool` expose `value`, `type`, and
///   `attribute_name`; this API accepts `VALUE` and `ATTRIBUTE` for them. Boolean `LAYER` is
///   intentionally rejected because this API has no `layer_name` setter.
/// * `NodeSocketString*`, `NodeSocketMenu`, and the supported datablock sockets expose `value` and
///   a VALUE-only `type`; this API accepts only `VALUE` for them.
/// * Geometry, matrix, bundle, closure, shader, integer-vector, and unsupported datablock sockets
///   are fallback-only (or have no generated modifier value) and are rejected before mutation.
///
/// The list is explicit rather than prefix-only so a future RNA socket family cannot silently
/// acquire a setter contract without an audit.
fn modifier_input_socket_mode(socket_type: &str) -> Result<ModifierInputSocketMode> {
    const VALUE_ONLY: &[&str] = &[
        "NodeSocketString",
        "NodeSocketStringFilePath",
        "NodeSocketMenu",
        "NodeSocketObject",
        "NodeSocketCollection",
        "NodeSocketTexture",
        "NodeSocketImage",
        "NodeSocketMaterial",
        "NodeSocketFont",
        "NodeSocketSound",
    ];

    const VALUE_OR_ATTRIBUTE: &[&str] = &[
        "NodeSocketBool",
        "NodeSocketColor",
        "NodeSocketRotation",
        "NodeSocketFloat",
        "NodeSocketFloatAngle",
        "NodeSocketFloatColorTemperature",
        "NodeSocketFloatDistance",
        "NodeSocketFloatFactor",
        "NodeSocketFloatFrequency",
        "NodeSocketFloatMass",
        "NodeSocketFloatPercentage",
        "NodeSocketFloatPixel",
        "NodeSocketFloatTime",
        "NodeSocketFloatTimeAbsolute",
        "NodeSocketFloatUnsigned",
        "NodeSocketFloatWavelength",
        "NodeSocketInt",
        "NodeSocketIntFactor",
        "NodeSocketIntPercentage",
        "NodeSocketIntPixel",
        "NodeSocketIntUnsigned",
        "NodeSocketVector",
        "NodeSocketVector2D",
        "NodeSocketVector4D",
        "NodeSocketVectorAcceleration",
        "NodeSocketVectorAcceleration2D",
        "NodeSocketVectorAcceleration4D",
        "NodeSocketVectorDirection",
        "NodeSocketVectorDirection2D",
        "NodeSocketVectorDirection4D",
        "NodeSocketVectorEuler",
        "NodeSocketVectorEuler2D",
        "NodeSocketVectorEuler4D",
        "NodeSocketVectorFactor",
        "NodeSocketVectorFactor2D",
        "NodeSocketVectorFactor4D",
        "NodeSocketVectorPercentage",
        "NodeSocketVectorPercentage2D",
        "NodeSocketVectorPercentage4D",
        "NodeSocketVectorPixel",
        "NodeSocketVectorPixel2D",
        "NodeSocketVectorPixel4D",
        "NodeSocketVectorTranslation",
        "NodeSocketVectorTranslation2D",
        "NodeSocketVectorTranslation4D",
        "NodeSocketVectorVelocity",
        "NodeSocketVectorVelocity2D",
        "NodeSocketVectorVelocity4D",
        "NodeSocketVectorXYZ",
        "NodeSocketVectorXYZ2D",
        "NodeSocketVectorXYZ4D",
    ];
    if VALUE_OR_ATTRIBUTE.contains(&socket_type) {
        return Ok(ModifierInputSocketMode::ValueOrAttribute);
    }
    if VALUE_ONLY.contains(&socket_type) {
        return Ok(ModifierInputSocketMode::ValueOnly);
    }
    Err(BlError::ValueError(format!(
        "geometry-nodes modifier input socket type {socket_type:?} is unsupported; only value-bearing VALUE sockets and numeric VALUE/ATTRIBUTE sockets are supported"
    )))
}

fn interface_item_attr(
    item: &Bound<'_, PyAny>,
    py: Python<'_>,
    index: usize,
    field: &'static str,
) -> Result<Option<String>> {
    match item.getattr(field) {
        Ok(value) => value.extract::<String>().map(Some).map_err(|error| {
            BlError::TypeError(format!(
                "geometry-nodes modifier interface item {index} field `{field}` must be a string: {error}"
            ))
        }),
        Err(error) if error.is_instance_of::<PyAttributeError>(py) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn interface_item_shape(
    item: &Bound<'_, PyAny>,
    py: Python<'_>,
    index: usize,
) -> Result<InterfaceItemShape> {
    Ok(InterfaceItemShape {
        item_type: interface_item_attr(item, py, index, "item_type")?,
        in_out: interface_item_attr(item, py, index, "in_out")?,
        name: interface_item_attr(item, py, index, "name")?,
        identifier: interface_item_attr(item, py, index, "identifier")?,
        socket_type: interface_item_attr(item, py, index, "bl_socket_idname")?,
    })
}

fn validate_geometry_node_group_family(family: &str) -> Result<()> {
    if family == "GeometryNodeTree" {
        Ok(())
    } else {
        Err(BlError::ValueError(format!(
            "geometry-nodes modifier requires a GeometryNodeTree node group, got {family:?}"
        )))
    }
}

/// Resolves `key` — an interface socket NAME or identifier — to the modifier's per-input item
/// object (`{value, type, attribute_name}` for value sockets). Interface identity is resolved
/// first, so inherited runtime-property attributes cannot shadow a named socket.
fn input_item<'py>(
    modifier: &NodesModifier,
    py: Python<'py>,
    key: &str,
) -> Result<Bound<'py, PyAny>> {
    use blr_sys::bpy::types::{NodeTreeInterfaceMethods, NodeTreeMethods, NodesModifierMethods};

    // Both names and identifiers are tied to the assigned interface. Do not query `inputs.key`
    // before this walk: `inputs.name` is an inherited PropertyGroup attribute, not a socket.
    let tree = modifier.node_group(py)?.ok_or_else(|| {
        BlError::ValueError(format!(
            "geometry-nodes modifier has no node group assigned, cannot resolve input {key:?}"
        ))
    })?;
    let family = tree
        .bind(py)
        .getattr(intern!(py, "bl_idname"))
        .map_err(|error| {
            BlError::TypeError(format!(
                "geometry-nodes modifier node group has malformed family metadata: {error}"
            ))
        })?
        .extract::<String>()
        .map_err(|error| {
            BlError::TypeError(format!(
                "geometry-nodes modifier node group family must be a string: {error}"
            ))
        })?;
    validate_geometry_node_group_family(&family)?;
    let interface = tree.interface(py)?.ok_or_else(|| {
        BlError::ValueError(format!(
            "geometry-nodes modifier's node group has no interface, cannot resolve input {key:?}"
        ))
    })?;
    let mut interface_inputs = Vec::new();
    for (index, item) in interface.items_tree(py)?.iter(py)?.into_iter().enumerate() {
        let bound = item.bind(py);
        let shape = interface_item_shape(bound.as_any(), py, index)?;
        if let Some(input) = parse_interface_item(index, shape)? {
            interface_inputs.push(input);
        }
    }
    let identity = select_interface_input(key, &interface_inputs)?;
    let properties = modifier.bind(py).getattr(intern!(py, "properties"))?;
    if properties.is_none() {
        return Err(BlError::TypeError(format!(
            "geometry-nodes modifier input {key:?} has no runtime properties container"
        )));
    }
    let inputs = properties.getattr(intern!(py, "inputs")).map_err(|error| {
        BlError::TypeError(format!(
            "geometry-nodes modifier input {key:?} has malformed runtime properties: {error}"
        ))
    })?;
    let item = inputs
        .getattr(identity.identifier.as_str())
        .map_err(|error| {
            if error.is_instance_of::<PyAttributeError>(py) {
                BlError::ValueError(format!(
                    "geometry-nodes modifier INPUT socket {key:?} ({}) has no runtime property",
                    identity.identifier
                ))
            } else {
                error.into()
            }
        })?;
    validate_modifier_input_shape(&item, key, identity, py)?;
    Ok(item)
}

#[cfg(test)]
mod lookup_tests {
    use super::*;

    fn interface_input(name: &str, identifier: &str) -> InterfaceInputIdentity {
        InterfaceInputIdentity {
            name: name.to_owned(),
            identifier: identifier.to_owned(),
            socket_type: "NodeSocketFloat".to_owned(),
        }
    }

    #[test]
    fn interface_name_wins_over_identifier_collision() {
        let inputs = [
            interface_input("Scale", "Socket_2"),
            interface_input("Socket_2", "Socket_3"),
        ];

        let selected = select_interface_input("Socket_2", &inputs)
            .expect("the interface-name match must be selected");
        assert_eq!(selected.name, "Socket_2");
        assert_eq!(selected.identifier, "Socket_3");
    }

    #[test]
    fn interface_name_collision_with_property_group_name_is_resolved() {
        let inputs = [interface_input("name", "Socket_1")];

        let selected = select_interface_input("name", &inputs)
            .expect("the interface name must not resolve the inherited `name` property");
        assert_eq!(selected.identifier, "Socket_1");
    }

    #[test]
    fn duplicate_interface_names_use_items_tree_order() {
        let inputs = [
            interface_input("Duplicate", "Socket_1"),
            interface_input("Duplicate", "Socket_2"),
        ];

        let selected = select_interface_input("Duplicate", &inputs)
            .expect("the first duplicate name must be selected deterministically");
        assert_eq!(selected.identifier, "Socket_1");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the table enumerates every malformed interface shape beside its expected field"
    )]
    fn malformed_interface_shapes_fail_before_modifier_access() {
        let cases = [
            (InterfaceItemShape::default(), "item_type"),
            (
                InterfaceItemShape {
                    item_type: Some("SOCKET".to_owned()),
                    ..InterfaceItemShape::default()
                },
                "in_out",
            ),
            (
                InterfaceItemShape {
                    item_type: Some("SOCKET".to_owned()),
                    in_out: Some("INPUT".to_owned()),
                    ..InterfaceItemShape::default()
                },
                "name",
            ),
            (
                InterfaceItemShape {
                    item_type: Some("SOCKET".to_owned()),
                    in_out: Some("INPUT".to_owned()),
                    name: Some("Scale".to_owned()),
                    ..InterfaceItemShape::default()
                },
                "identifier",
            ),
            (
                InterfaceItemShape {
                    item_type: Some("SOCKET".to_owned()),
                    in_out: Some("INPUT".to_owned()),
                    name: Some("Scale".to_owned()),
                    identifier: Some("Socket_1".to_owned()),
                    ..InterfaceItemShape::default()
                },
                "bl_socket_idname",
            ),
        ];

        for (shape, field) in cases {
            let error = parse_interface_item(0, shape).expect_err("malformed shape must fail");
            assert!(
                matches!(error, BlError::TypeError(_)),
                "missing {field} must be a precise type error: {error}"
            );
            assert!(
                error.to_string().contains(field),
                "error must identify missing {field}"
            );
        }

        let parsed = parse_interface_item(
            0,
            InterfaceItemShape {
                item_type: Some("SOCKET".to_owned()),
                in_out: Some("INPUT".to_owned()),
                name: Some("Scale".to_owned()),
                identifier: Some("Socket_1".to_owned()),
                socket_type: Some("NodeSocketFloat".to_owned()),
            },
        )
        .expect("complete input shape must parse")
        .expect("input shape produces an identity");
        assert_eq!(parsed.name, "Scale");
        assert_eq!(parsed.identifier, "Socket_1");
        assert_eq!(parsed.socket_type, "NodeSocketFloat");

        let error = parse_interface_item(
            0,
            InterfaceItemShape {
                item_type: Some("SOCKET".to_owned()),
                in_out: Some("INVALID".to_owned()),
                name: Some("Scale".to_owned()),
                identifier: Some("Socket_1".to_owned()),
                socket_type: Some("NodeSocketFloat".to_owned()),
            },
        )
        .expect_err("unsupported socket direction must fail");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "invalid socket direction must be a value error"
        );
        assert!(
            error.to_string().contains("in_out"),
            "direction error must identify in_out"
        );

        let error = parse_interface_item(
            0,
            InterfaceItemShape {
                item_type: Some("SOCKET".to_owned()),
                in_out: Some("OUTPUT".to_owned()),
                ..InterfaceItemShape::default()
            },
        )
        .expect_err("an output socket still requires a complete shape");
        assert!(
            matches!(error, BlError::TypeError(_)),
            "incomplete output socket must be a type error"
        );
        assert!(
            error.to_string().contains("name"),
            "incomplete socket error must identify name"
        );

        for (field, shape) in [
            (
                "item_type",
                InterfaceItemShape {
                    item_type: Some("BROKEN".to_owned()),
                    ..InterfaceItemShape::default()
                },
            ),
            (
                "name",
                InterfaceItemShape {
                    item_type: Some("SOCKET".to_owned()),
                    in_out: Some("INPUT".to_owned()),
                    name: Some(String::new()),
                    identifier: Some("Socket_1".to_owned()),
                    socket_type: Some("NodeSocketFloat".to_owned()),
                },
            ),
            (
                "identifier",
                InterfaceItemShape {
                    item_type: Some("SOCKET".to_owned()),
                    in_out: Some("INPUT".to_owned()),
                    name: Some("Scale".to_owned()),
                    identifier: Some(String::new()),
                    socket_type: Some("NodeSocketFloat".to_owned()),
                },
            ),
            (
                "bl_socket_idname",
                InterfaceItemShape {
                    item_type: Some("SOCKET".to_owned()),
                    in_out: Some("INPUT".to_owned()),
                    name: Some("Scale".to_owned()),
                    identifier: Some("Socket_1".to_owned()),
                    socket_type: Some(String::new()),
                },
            ),
        ] {
            let error = parse_interface_item(0, shape).expect_err("invalid shape must fail");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "invalid {field} must be a value error: {error}"
            );
            assert!(
                error.to_string().contains(field),
                "error must identify invalid {field}"
            );
        }

        assert!(
            parse_interface_item(
                0,
                InterfaceItemShape {
                    item_type: Some("PANEL".to_owned()),
                    ..InterfaceItemShape::default()
                },
            )
            .expect("panels are valid non-input items")
            .is_none(),
            "panel interface item must not produce a socket identity"
        );
    }

    #[test]
    fn non_geometry_group_family_is_rejected_before_input_lookup() {
        let error = validate_geometry_node_group_family("ShaderNodeTree")
            .expect_err("a non-geometry group cannot drive a geometry modifier");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "non-geometry group must be a value error"
        );
        assert!(
            error.to_string().contains("GeometryNodeTree"),
            "group-family error must identify GeometryNodeTree"
        );
        validate_geometry_node_group_family("GeometryNodeTree")
            .expect("the geometry group family is accepted");
    }

    #[test]
    fn runtime_socket_family_contract_is_explicit() {
        for socket_type in [
            "NodeSocketBool",
            "NodeSocketColor",
            "NodeSocketRotation",
            "NodeSocketFloat",
            "NodeSocketFloatFactor",
            "NodeSocketInt",
            "NodeSocketIntPercentage",
            "NodeSocketVector",
            "NodeSocketVector4D",
        ] {
            assert!(
                matches!(
                    modifier_input_socket_mode(socket_type),
                    Ok(ModifierInputSocketMode::ValueOrAttribute)
                ),
                "{socket_type} accepts VALUE/ATTRIBUTE"
            );
        }
        for socket_type in [
            "NodeSocketString",
            "NodeSocketStringFilePath",
            "NodeSocketMenu",
            "NodeSocketObject",
            "NodeSocketCollection",
            "NodeSocketTexture",
            "NodeSocketImage",
            "NodeSocketMaterial",
            "NodeSocketFont",
            "NodeSocketSound",
        ] {
            assert!(
                matches!(
                    modifier_input_socket_mode(socket_type),
                    Ok(ModifierInputSocketMode::ValueOnly)
                ),
                "{socket_type} accepts VALUE only"
            );
        }
        for socket_type in [
            "NodeSocketGeometry",
            "NodeSocketMatrix",
            "NodeSocketBundle",
            "NodeSocketClosure",
            "NodeSocketShader",
            "NodeSocketIntVector3D",
            "NodeSocketScene",
            "NodeSocketText",
            "NodeSocketMask",
            "NodeSocketVirtual",
            "NodeSocketFuture",
        ] {
            let error = modifier_input_socket_mode(socket_type)
                .expect_err("fallback-only or unknown socket must be rejected");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "unsupported socket {socket_type} must be a value error"
            );
            assert!(
                error.to_string().contains("unsupported"),
                "unsupported socket {socket_type} error must say unsupported"
            );
        }
    }

    #[test]
    fn bake_id_validation_rejects_out_of_range_and_absent_ids_without_side_effects() {
        let current = [0_i64, 17, i64::from(i32::MAX)];
        for bake_id in current {
            validate_bake_id(bake_id, &current).expect("current in-range ID is valid");
        }
        for bake_id in [-1_i64, i64::from(i32::MAX) + 1, i64::MAX] {
            let error = validate_bake_id(bake_id, &current)
                .expect_err("out-of-range ID must fail before any bake operation");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "out-of-range bake ID {bake_id} must be a value error"
            );
            assert!(
                error.to_string().contains("range"),
                "out-of-range bake ID {bake_id} error must identify the range"
            );
        }
        let error = validate_bake_id(18, &current)
            .expect_err("an absent in-range ID must fail before any bake operation");
        assert!(
            matches!(error, BlError::ValueError(_)),
            "absent bake ID must be a value error"
        );
        assert!(
            error.to_string().contains("not present"),
            "absent bake ID error must identify absence"
        );
        assert_eq!(current, [0_i64, 17, i64::from(i32::MAX)]);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "each malformed Python property shape is built and rejected in one fixture"
    )]
    fn malformed_modifier_property_shapes_fail_before_writes() {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let identity = interface_input("Density", "Socket_1");
            let namespace = |identifier: &str| {
                let item = py
                    .import(intern!(py, "types"))?
                    .getattr(intern!(py, "SimpleNamespace"))?
                    .call0()?;
                item.setattr(intern!(py, "name"), identifier)?;
                let descriptor = py
                    .import(intern!(py, "types"))?
                    .getattr(intern!(py, "SimpleNamespace"))?
                    .call0()?;
                descriptor.setattr(intern!(py, "identifier"), identifier)?;
                item.setattr(intern!(py, "bl_rna"), descriptor)?;
                Ok::<_, PyErr>(item)
            };

            let missing_value = namespace("Socket_1")?;
            let error = validate_modifier_input_shape(&missing_value, "Density", &identity, py)
                .expect_err("missing value must be rejected");
            assert!(
                matches!(error, BlError::TypeError(_)),
                "missing modifier value must be a type error"
            );
            assert!(
                error.to_string().contains("value"),
                "missing modifier value error must identify value"
            );

            let mismatched_descriptor = namespace("Socket_1")?;
            mismatched_descriptor
                .getattr(intern!(py, "bl_rna"))?
                .setattr(intern!(py, "identifier"), "Socket_2")?;
            mismatched_descriptor.setattr(intern!(py, "value"), 1.0_f64)?;
            let error =
                validate_modifier_input_shape(&mismatched_descriptor, "Density", &identity, py)
                    .expect_err("a runtime property with the wrong identity is malformed");
            assert!(
                matches!(error, BlError::TypeError(_)),
                "mismatched modifier descriptor must be a type error"
            );
            assert!(
                error.to_string().contains("Socket_1"),
                "descriptor error must identify the expected socket"
            );

            let type_without_attribute = namespace("Socket_1")?;
            type_without_attribute.setattr(intern!(py, "value"), 1.0_f64)?;
            type_without_attribute.setattr(intern!(py, "type"), "ATTRIBUTE")?;
            let error =
                validate_modifier_input_shape(&type_without_attribute, "Density", &identity, py)
                    .expect_err("ATTRIBUTE without an attribute field is malformed");
            assert!(
                matches!(error, BlError::TypeError(_)),
                "ATTRIBUTE mode without a name must be a type error"
            );
            assert!(
                error.to_string().contains("attribute_name"),
                "missing attribute error must identify attribute_name"
            );

            let value_only_identity = InterfaceInputIdentity {
                name: "Label".to_owned(),
                identifier: "Socket_2".to_owned(),
                socket_type: "NodeSocketString".to_owned(),
            };
            let value_only = namespace("Socket_2")?;
            value_only.setattr(intern!(py, "value"), String::new())?;
            value_only.setattr(intern!(py, "type"), "VALUE")?;
            validate_modifier_input_shape(&value_only, "Label", &value_only_identity, py)
                .expect("a VALUE-only scalar/reference input is valid");

            let attribute_without_type = namespace("Socket_1")?;
            attribute_without_type.setattr(intern!(py, "value"), 1.0_f64)?;
            attribute_without_type.setattr(intern!(py, "attribute_name"), "density")?;
            let error =
                validate_modifier_input_shape(&attribute_without_type, "Density", &identity, py)
                    .expect_err("an attribute name without a mode is malformed");
            assert!(
                matches!(error, BlError::TypeError(_)),
                "attribute name without a mode must be a type error"
            );
            assert!(
                error.to_string().contains("type"),
                "missing mode error must identify type"
            );

            let invalid_type = namespace("Socket_1")?;
            invalid_type.setattr(intern!(py, "value"), 1.0_f64)?;
            invalid_type.setattr(intern!(py, "type"), "BROKEN")?;
            invalid_type.setattr(intern!(py, "attribute_name"), "density")?;
            let error = validate_modifier_input_shape(&invalid_type, "Density", &identity, py)
                .expect_err("an unknown modifier input mode is malformed");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "unknown modifier input mode must be a value error"
            );
            assert!(
                error.to_string().contains("VALUE"),
                "unknown mode error must identify VALUE"
            );

            let non_string_attribute = namespace("Socket_1")?;
            non_string_attribute.setattr(intern!(py, "value"), 1.0_f64)?;
            non_string_attribute.setattr(intern!(py, "type"), "ATTRIBUTE")?;
            non_string_attribute.setattr(intern!(py, "attribute_name"), 7_i32)?;
            let error =
                validate_modifier_input_shape(&non_string_attribute, "Density", &identity, py)
                    .expect_err("a non-string attribute name is malformed");
            assert!(
                matches!(error, BlError::TypeError(_)),
                "non-string attribute name must be a type error"
            );
            assert!(
                error.to_string().contains("attribute_name"),
                "attribute name error must identify attribute_name"
            );

            let bool_identity = InterfaceInputIdentity {
                name: "Enabled".to_owned(),
                identifier: "Socket_3".to_owned(),
                socket_type: "NodeSocketBool".to_owned(),
            };
            let bool_layer = namespace("Socket_3")?;
            bool_layer.setattr(intern!(py, "value"), true)?;
            bool_layer.setattr(intern!(py, "type"), "LAYER")?;
            bool_layer.setattr(intern!(py, "attribute_name"), "mask")?;
            let error = validate_modifier_input_shape(&bool_layer, "Enabled", &bool_identity, py)
                .expect_err("Boolean LAYER mode must be rejected before mutation");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "Boolean LAYER mode must be a value error"
            );
            assert!(
                error.to_string().contains("LAYER"),
                "Boolean mode error must identify LAYER"
            );

            let fallback_identity = InterfaceInputIdentity {
                name: "Geometry".to_owned(),
                identifier: "Socket_4".to_owned(),
                socket_type: "NodeSocketGeometry".to_owned(),
            };
            let fallback = namespace("Socket_4")?;
            let error =
                validate_modifier_input_shape(&fallback, "Geometry", &fallback_identity, py)
                    .expect_err("fallback-only sockets must be rejected before mutation");
            assert!(
                matches!(error, BlError::ValueError(_)),
                "fallback-only socket must be a value error"
            );
            assert!(
                error.to_string().contains("unsupported"),
                "fallback-only socket error must say unsupported"
            );

            Ok(())
        })
        .expect("Python shape fixtures must run");
    }
}

/// Tags the modifier's owning object so the depsgraph re-evaluates after a nested property write
/// (never `Depsgraph.update()` — it segfaults background bpy).
fn tag_owner(modifier: &Bound<'_, PyAny>) -> Result<()> {
    let py = modifier.py();
    let owner = modifier.getattr(intern!(py, "id_data"))?;
    // Resolving `id_data` is pre-dispatch; fence the update call and preserve its Python error.
    mesh_geometry::fenced(|| owner.call_method0(intern!(py, "update_tag")).map(|_| ()))
}

/// Snapshot of every modifier-input field the setters below can change.
struct InputSnapshot {
    value: Py<PyAny>,
    input_type: Option<Py<PyAny>>,
    attribute_name: Option<Py<PyAny>>,
}

fn optional_input_attr(
    item: &Bound<'_, PyAny>,
    py: Python<'_>,
    name: &str,
) -> Result<Option<Py<PyAny>>> {
    match item.getattr(name) {
        Ok(value) => Ok(Some(value.unbind())),
        Err(error) if error.is_instance_of::<PyAttributeError>(py) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn snapshot_input(item: &Bound<'_, PyAny>, py: Python<'_>) -> Result<InputSnapshot> {
    Ok(InputSnapshot {
        value: item.getattr(intern!(py, "value"))?.unbind(),
        input_type: optional_input_attr(item, py, "type")?,
        attribute_name: optional_input_attr(item, py, "attribute_name")?,
    })
}

/// Checks the runtime property-group shape before any descriptor write. Field-capable inputs have
/// `value`, `type`, and `attribute_name`; scalar/reference inputs expose `value` and
/// `type == VALUE` without `attribute_name`. Inherited attributes, unsupported socket families, or
/// unsupported modes are rejected as a malformed interface/property pairing.
fn validate_runtime_descriptor(
    item: &Bound<'_, PyAny>,
    key: &str,
    identity: &InterfaceInputIdentity,
    py: Python<'_>,
) -> Result<()> {
    let descriptor = item.getattr(intern!(py, "bl_rna")).map_err(|error| {
        if error.is_instance_of::<PyAttributeError>(py) {
            BlError::TypeError(format!(
                "geometry-nodes modifier input {key:?} ({}) is malformed: missing runtime descriptor",
                identity.identifier
            ))
        } else {
            error.into()
        }
    })?;
    let descriptor_identifier = descriptor
        .getattr(intern!(py, "identifier"))
        .map_err(|error| {
            BlError::TypeError(format!(
                "geometry-nodes modifier input {key:?} ({}) has malformed runtime descriptor: {error}",
                identity.identifier
            ))
        })?
        .extract::<String>()
        .map_err(|error| {
            BlError::TypeError(format!(
                "geometry-nodes modifier input {key:?} ({}) runtime descriptor identifier must be a string: {error}",
                identity.identifier
            ))
        })?;
    if descriptor_identifier != identity.identifier {
        return Err(BlError::TypeError(format!(
            "geometry-nodes modifier input {key:?} ({}) resolved to runtime descriptor {descriptor_identifier:?}, expected {:?}",
            identity.identifier, identity.identifier
        )));
    }
    Ok(())
}

fn validate_modifier_input_shape(
    item: &Bound<'_, PyAny>,
    key: &str,
    identity: &InterfaceInputIdentity,
    py: Python<'_>,
) -> Result<()> {
    let socket_mode = modifier_input_socket_mode(&identity.socket_type)?;
    validate_runtime_descriptor(item, key, identity, py)?;
    // Blender 5.2's runtime interface-input properties expose `name` as an empty display label;
    // it is not the socket identity and must not be compared with `Socket_N`. The authoritative
    // runtime identity is the RNA descriptor identifier validated above. In particular, a direct
    // `properties.inputs.<identifier>` lookup can legitimately print as
    // `Socket_N("")` while its `bl_rna.identifier` remains `Socket_N`.
    if let Err(error) = item.getattr(intern!(py, "value")) {
        return if error.is_instance_of::<PyAttributeError>(py) {
            Err(BlError::TypeError(format!(
                "geometry-nodes modifier input {key:?} ({}) is malformed: missing `value`",
                identity.identifier
            )))
        } else {
            Err(error.into())
        };
    }

    let input_type = optional_input_attr(item, py, "type")?;
    let attribute_name = optional_input_attr(item, py, "attribute_name")?;
    let Some(input_type) = input_type else {
        return Err(BlError::TypeError(format!(
            "geometry-nodes modifier input {key:?} ({}) is malformed: missing `type`",
            identity.identifier
        )));
    };

    let input_type = input_type.bind(py).extract::<String>().map_err(|error| {
        BlError::TypeError(format!(
            "geometry-nodes modifier input {key:?} ({}) has a non-string `type`: {error}",
            identity.identifier
        ))
    })?;
    match socket_mode {
        ModifierInputSocketMode::ValueOnly => {
            if input_type != "VALUE" {
                return Err(BlError::ValueError(format!(
                    "geometry-nodes modifier input {key:?} ({}) has unsupported `type` {input_type:?}; this socket supports only `VALUE`",
                    identity.identifier
                )));
            }
            if attribute_name.is_some() {
                return Err(BlError::TypeError(format!(
                    "geometry-nodes modifier input {key:?} ({}) is malformed: VALUE-only socket has unexpected `attribute_name`",
                    identity.identifier
                )));
            }
        }
        ModifierInputSocketMode::ValueOrAttribute => {
            if input_type == "LAYER" {
                return Err(BlError::ValueError(format!(
                    "geometry-nodes modifier input {key:?} ({}) uses unsupported Boolean `LAYER` mode; only `VALUE` and `ATTRIBUTE` are supported",
                    identity.identifier
                )));
            }
            if input_type != "VALUE" && input_type != "ATTRIBUTE" {
                return Err(BlError::ValueError(format!(
                    "geometry-nodes modifier input {key:?} ({}) has invalid `type` {input_type:?}; expected `VALUE` or `ATTRIBUTE`",
                    identity.identifier
                )));
            }
            if attribute_name.is_none() {
                return Err(BlError::TypeError(format!(
                    "geometry-nodes modifier input {key:?} ({}) is malformed: VALUE/ATTRIBUTE socket requires `attribute_name`",
                    identity.identifier
                )));
            }
        }
    }
    if let Some(attribute_name) = attribute_name {
        attribute_name
            .bind(py)
            .extract::<String>()
            .map_err(|error| {
                BlError::TypeError(format!(
                    "geometry-nodes modifier input {key:?} ({}) has a non-string `attribute_name`: {error}",
                    identity.identifier
                ))
            })?;
    }
    Ok(())
}

/// Restores all snapshotted fields, attempting every write even if an earlier one fails.
fn restore_input(item: &Bound<'_, PyAny>, py: Python<'_>, snapshot: InputSnapshot) -> Result<()> {
    mesh_geometry::fenced(|| {
        let mut restored = item
            .setattr(intern!(py, "value"), snapshot.value.bind(py))
            .map_err(Into::into);
        if let Some(attribute_name) = snapshot.attribute_name {
            restored = python_helpers::finish_with_cleanup(
                restored,
                item.setattr(intern!(py, "attribute_name"), attribute_name.bind(py))
                    .map_err(Into::into),
            );
        }
        if let Some(input_type) = snapshot.input_type {
            restored = python_helpers::finish_with_cleanup(
                restored,
                item.setattr(intern!(py, "type"), input_type.bind(py))
                    .map_err(Into::into),
            );
        }
        restored
    })
}

/// Restores the nested input fields and then retags the owning ID. The tag is deliberately a
/// separate, non-restorable side effect: even when one or more field restores fail, Blender must
/// be told to reevaluate the owner with whatever state restoration managed to leave behind.
fn restore_input_with_tag(
    item: &Bound<'_, PyAny>,
    modifier: &Bound<'_, PyAny>,
    py: Python<'_>,
    snapshot: InputSnapshot,
) -> Result<()> {
    python_helpers::finish_with_cleanup(restore_input(item, py, snapshot), tag_owner(modifier))
}

/// Runs the shared VALUE/ATTRIBUTE mutation shape. The full-state restore is registered before
/// the first setter because a Python descriptor may mutate Blender and still return an error.
fn run_input_mutation<'a, Integrity, Prepare, Mutate, Tag, Restore>(
    operation: &'static str,
    integrity: Integrity,
    prepare: Option<Prepare>,
    mutate: Mutate,
    tag: Tag,
    restore: Restore,
) -> Result<()>
where
    Integrity: Fn() -> Result<()> + Copy,
    Prepare: FnOnce() -> Result<()>,
    Mutate: FnOnce() -> Result<()>,
    Tag: FnOnce() -> Result<()>,
    Restore: FnOnce() -> Result<()> + 'a,
{
    transaction::run(operation, |runner| {
        if let Some(prepare) = prepare {
            runner.non_restorable_dispatch_with_rollback(
                || {
                    mesh_geometry::fenced_outcome(prepare).map_attempted(|result| {
                        python_helpers::finish_with_cleanup(result, integrity())
                    })
                },
                restore,
            )?;
            runner.non_restorable_dispatch(|| {
                mesh_geometry::fenced_outcome(mutate).map_attempted(|result| {
                    python_helpers::finish_with_cleanup(result, integrity())
                })
            })?;
        } else {
            runner.non_restorable_dispatch_with_rollback(
                || {
                    mesh_geometry::fenced_outcome(mutate).map_attempted(|result| {
                        python_helpers::finish_with_cleanup(result, integrity())
                    })
                },
                restore,
            )?;
        }
        // update_tag changes the owner/depsgraph state and has no inverse. Treat a failed call as
        // an uncertain mutation, so rollback runs and the result carries the exact completed-step
        // count (including the prepare and value writes when they succeeded).
        runner.non_restorable_step(|| python_helpers::finish_with_cleanup(tag(), integrity()))?;
        Ok(())
    })
}

/// Runs `bpy.context.view_layer.update()` so the modifier's `bakes` collection is populated/synced
/// before a bake (never `Depsgraph.update()` — it segfaults background bpy).
fn sync_bakes(py: Python<'_>) -> Result<()> {
    let view_layer = py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "view_layer"))?;
    let update = view_layer.getattr(intern!(py, "update"))?;
    // `view_layer.update` may run handlers that observe evaluated-mesh reservations.
    mesh_geometry::fenced(|| update.call0().map(|_| ()))
}

/// Builds the operator context override (`object`/`active_object`/`selected_objects`) for the
/// modifier's owning object, and returns it with the object's `session_uid` and the modifier name —
/// the arguments the geometry-nodes bake operators require.
fn bake_context<'py>(
    modifier: &NodesModifier,
    py: Python<'py>,
) -> Result<(Bound<'py, PyDict>, i64, String)> {
    let object = modifier.bind(py).getattr(intern!(py, "id_data"))?;
    let session_uid: i64 = object.getattr(intern!(py, "session_uid"))?.extract()?;
    let name: String = modifier.bind(py).getattr(intern!(py, "name"))?.extract()?;
    let overrides = PyDict::new(py);
    overrides.set_item(intern!(py, "object"), &object)?;
    overrides.set_item(intern!(py, "active_object"), &object)?;
    overrides.set_item(intern!(py, "selected_objects"), PyList::new(py, [&object])?)?;
    Ok((overrides, session_uid, name))
}

/// Collects the `bake_id` of every bake entry in the modifier (one per `GeometryNodeBake` node and
/// per simulation zone).
fn bake_ids(modifier: &NodesModifier, py: Python<'_>) -> Result<Vec<i64>> {
    use blr_sys::bpy::types::{NodesModifierBakeMethods, NodesModifierMethods};

    let mut ids = Vec::new();
    for bake in modifier.bakes(py)?.iter(py)? {
        ids.push(bake.bake_id(py)?);
    }
    Ok(ids)
}

/// Validates the public integer representation before any bake context or operator work. Blender
/// exposes the operator property as a signed 32-bit integer, so accepting a wider Rust integer
/// would otherwise allow Python/RNA coercion to clamp or reject it after state has changed.
fn validate_bake_id(bake_id: i64, bake_ids: &[i64]) -> Result<()> {
    if !(0..=i64::from(i32::MAX)).contains(&bake_id) {
        return Err(BlError::ValueError(format!(
            "geometry-nodes bake_id {bake_id} is outside the supported range 0..={}",
            i32::MAX
        )));
    }
    if !bake_ids.contains(&bake_id) {
        return Err(BlError::ValueError(format!(
            "geometry-nodes bake_id {bake_id} is not present in the modifier's current bake entries"
        )));
    }
    Ok(())
}

/// Runs a per-entry bake operator (`geometry_node_bake_single` / `geometry_node_bake_delete_single`)
/// for one `bake_id`. Must be called while a [`TempOverride`] for the object is active.
fn bake_op_single(
    py: Python<'_>,
    op: &str,
    session_uid: i64,
    modifier_name: &str,
    bake_id: i64,
) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "session_uid"), session_uid)?;
    kwargs.set_item(intern!(py, "modifier_name"), modifier_name)?;
    kwargs.set_item(intern!(py, "bake_id"), bake_id)?;
    mesh_geometry::fenced(|| bpy::ops_call(py, "object", op, &kwargs).map(|_| ()))
}

/// Runs a batch of Blender calls whose effects cannot be inverted reliably. A failed call may have
/// committed cache state before reporting an error, so each call is marked non-restorable and the
/// shared runner returns a structural [`BlError::PartialMutation`] with the count of preceding
/// calls known to have completed.
fn run_uncertain_batch<I, F>(operation: &'static str, ids: I, apply: F) -> Result<()>
where
    I: IntoIterator,
    F: FnMut(I::Item) -> Result<()>,
{
    run_checked_uncertain_batch(operation, ids, || Ok(()), apply)
}

/// Runs an uncertain batch while checking runtime integrity around every operator call.
/// A successful call is counted before the post-call check, since invalidation can occur inside
/// Blender while the operator itself still returns successfully.
fn run_checked_uncertain_batch<I, Integrity, F>(
    operation: &'static str,
    ids: I,
    mut integrity: Integrity,
    mut apply: F,
) -> Result<()>
where
    I: IntoIterator,
    Integrity: FnMut() -> Result<()>,
    F: FnMut(I::Item) -> Result<()>,
{
    transaction::run(operation, |runner| {
        for (index, id) in ids.into_iter().enumerate() {
            if let Err(source) = integrity() {
                if index == 0 {
                    return Err(source);
                }
                return Err(BlError::PartialMutation {
                    operation,
                    completed_steps: index,
                    source: Box::new(source),
                });
            }
            runner.non_restorable_step(|| apply(id))?;
            if let Err(source) = integrity() {
                return Err(BlError::PartialMutation {
                    operation,
                    completed_steps: index + 1,
                    source: Box::new(source),
                });
            }
        }
        Ok(())
    })
}

/// Combines an uncertain cache operation with override cleanup. If every cache call succeeded but
/// cleanup failed, the cache mutation is still real and cannot be reported as an ordinary cleanup
/// error; classify that outcome as a partial mutation with the exact completed-step count.
fn finish_uncertain_with_cleanup<T>(
    operation: &'static str,
    completed_steps: usize,
    primary: Result<T>,
    cleanup: Result<()>,
) -> Result<T> {
    match primary {
        Err(primary) => python_helpers::finish_with_cleanup(Err(primary), cleanup),
        Ok(value) => match cleanup {
            Ok(()) => Ok(value),
            Err(cleanup) if completed_steps > 0 => Err(BlError::PartialMutation {
                operation,
                completed_steps,
                source: Box::new(cleanup),
            }),
            Err(cleanup) => Err(cleanup),
        },
    }
}

/// Runs a simulation-cache operator (`simulation_nodes_cache_bake` / `simulation_nodes_cache_delete`)
/// with `selected=True`. Must be called while a [`TempOverride`] for the object is active.
fn sim_op(py: Python<'_>, op: &str) -> Result<()> {
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "selected"), true)?;
    mesh_geometry::fenced(|| bpy::ops_call(py, "object", op, &kwargs).map(|_| ()))
}

/// Modifier-level group-input access for the generated [`NodesModifier`] newtype.
pub trait NodesModifierExt {
    /// Sets a modifier-level group input to a single value. `key` is an interface socket NAME or a
    /// `Socket_N` identifier; NAME matching takes precedence when a key matches both, and duplicate
    /// names follow the assigned interface's `items_tree` order. The write lands on
    /// `properties.inputs.<identifier>.value` and the owning object is tagged
    /// (`id_data.update_tag()`) so the depsgraph re-evaluates. The input is also reset to VALUE
    /// mode, so the value takes effect even if the input was previously driven by an attribute
    /// (see [`set_input_attribute`](NodesModifierExt::set_input_attribute)).
    ///
    /// A malformed interface/property shape is rejected before mutation. If a Blender descriptor
    /// fails after a write may have begun, the prior input state is restored when possible and the
    /// result reports [`crate::error::BlError::PartialMutation`] (with cleanup diagnostics when
    /// restoration also fails). Supported socket families and their runtime VALUE/ATTRIBUTE
    /// contract are enforced by the pinned `modifier_input_socket_mode` contract; fallback-only
    /// sockets and Boolean `LAYER` mode are rejected before any setter runs.
    /// Reading evaluated data afterwards still requires a `view_layer.update()`. The dispatched
    /// owner `update_tag()` invalidates outstanding evaluated-mesh reservations.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if no node group or interface is assigned, the group is not
    /// a `GeometryNodeTree`, `key` matches no INPUT socket, or the input has no runtime property,
    /// and [`BlError::TypeError`] if the interface or runtime property shape is malformed. Socket
    /// families outside the pinned VALUE/ATTRIBUTE contract are also rejected with
    /// [`BlError::ValueError`] before mutation. Once the first setter is dispatched, a failed
    /// setter or owner `update_tag()` is reported as [`BlError::PartialMutation`] after the prior
    /// input state is restored, or as [`BlError::PrimaryAndCleanup`] if restoration also fails.
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
        value: V,
    ) -> Result<()>;
    /// Reads a modifier-level group input value (same interface-name-first key resolution),
    /// extracted to `V`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if no node group or interface is assigned, the group is not
    /// a `GeometryNodeTree`, `key` matches no INPUT socket, or the input has no runtime property,
    /// and [`BlError::TypeError`] if the interface or runtime property shape is malformed.
    /// Propagates the Python error if the value cannot be read or extracted to `V`.
    fn input_value<'py, V: for<'a> FromPyObject<'a, 'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
    ) -> Result<V>;
    /// Drives the input identified by `key` from the named mesh attribute `attribute_name` instead
    /// of a single value: sets the input's mode to ATTRIBUTE and records the attribute name, then
    /// tags the owning object. An empty `attribute_name` is accepted (bpy treats it as "no
    /// attribute set yet"). Key resolution matches [`set_input`](NodesModifierExt::set_input);
    /// reading evaluated data afterwards still requires a `view_layer.update()`. The dispatched
    /// owner `update_tag()` invalidates outstanding evaluated-mesh reservations.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if no node group or interface is assigned, the group is not
    /// a `GeometryNodeTree`, `key` matches no INPUT socket, or the input has no runtime property,
    /// and [`BlError::TypeError`] if the interface or runtime property shape is malformed. An input
    /// without a VALUE/ATTRIBUTE toggle and attribute name is rejected with [`BlError::ValueError`]
    /// before mutation. Once the first setter is dispatched, a failed setter or owner
    /// `update_tag()` is reported as [`BlError::PartialMutation`] after the prior input state is
    /// restored, or as [`BlError::PrimaryAndCleanup`] if restoration also fails.
    fn set_input_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        key: &str,
        attribute_name: &str,
    ) -> Result<()>;
    /// Returns `Some(attribute_name)` when the input identified by `key` is in ATTRIBUTE mode, or
    /// `None` when it is in VALUE mode (the mode is authoritative — a stale attribute name left over
    /// from a previous ATTRIBUTE assignment is not reported while the input is in VALUE mode).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if no node group or interface is assigned, the group is not
    /// a `GeometryNodeTree`, `key` matches no INPUT socket, or the input has no runtime property,
    /// and [`BlError::TypeError`] if the interface or runtime property shape is malformed.
    /// Propagates Python errors, other than a missing `type` field, from reading the mode or
    /// attribute name.
    fn input_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<Option<String>>;
    /// Returns whether the input identified by `key` is driven by an attribute (mode == ATTRIBUTE).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if no node group or interface is assigned, the group is not
    /// a `GeometryNodeTree`, `key` matches no INPUT socket, or the input has no runtime property,
    /// and [`BlError::TypeError`] if the interface or runtime property shape is malformed.
    /// Propagates Python errors, other than a missing `type` field, from reading the mode.
    fn input_uses_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<bool>;
    /// Bakes every bake entry in this modifier — each `GeometryNodeBake` node and each simulation
    /// zone (the latter as a single frame). Syncs `bakes` (`view_layer.update()`), then runs
    /// `geometry_node_bake_single` per entry under a context override for the owning object. Honors
    /// the bake target/directory configured on each entry (and the modifier's `bake_directory`).
    /// Cache operators have no reliable inverse; a failed entry returns
    /// [`crate::error::BlError::PartialMutation`] with the number of preceding entries known to
    /// have completed. For a full-range simulation cache use
    /// [`bake_simulations`](NodesModifierExt::bake_simulations).
    ///
    /// # Errors
    ///
    /// Propagates Python errors from `view_layer.update()`, reading the `bakes` collection, or
    /// building the context override, and the error from entering the override, before any operator
    /// runs. A failed operator returns [`BlError::PartialMutation`]; if closing the override also
    /// fails, [`BlError::PrimaryAndCleanup`] retains both errors. If every operator succeeds but
    /// closing the override fails, that failure is reported as [`BlError::PartialMutation`] when at
    /// least one entry was baked and returned unchanged otherwise.
    fn bake(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Bakes a single bake entry by its `bake_id` (read from `self.bakes(py)?.iter(py)?`), via
    /// `geometry_node_bake_single`. The ID must be in `0..=i32::MAX` and present in the current
    /// `bakes` collection; invalid IDs return before context/operator mutation. A failed operator
    /// is reported as [`crate::error::BlError::PartialMutation`] because cache writes have no
    /// reliable inverse.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `bake_id` is outside `0..=i32::MAX` or is not present in
    /// the synced `bakes` collection. Propagates Python errors from `view_layer.update()`, reading
    /// the `bakes` collection, or building the context override, and the error from entering the
    /// override, before any operator runs. A failed operator returns [`BlError::PartialMutation`];
    /// if closing the override also fails, [`BlError::PrimaryAndCleanup`] retains both errors. If
    /// the operator succeeds but closing the override fails, that failure is reported as
    /// [`BlError::PartialMutation`].
    fn bake_single(&self, access: SessionAccess<'_, '_>, bake_id: i64) -> Result<()>;
    /// Clears all baked data for this modifier: loops `bakes` running
    /// `geometry_node_bake_delete_single` per `bake_id` (there is no delete-all operator). A
    /// failed entry returns [`crate::error::BlError::PartialMutation`] with the preceding-entry
    /// count.
    ///
    /// # Errors
    ///
    /// Propagates Python errors from `view_layer.update()`, reading the `bakes` collection, or
    /// building the context override, and the error from entering the override, before any operator
    /// runs. A failed operator returns [`BlError::PartialMutation`]; if closing the override also
    /// fails, [`BlError::PrimaryAndCleanup`] retains both errors. If every operator succeeds but
    /// closing the override fails, that failure is reported as [`BlError::PartialMutation`] when at
    /// least one entry was deleted and returned unchanged otherwise.
    fn delete_bakes(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Bakes all simulation zones on this modifier's object over the scene frame range
    /// (`simulation_nodes_cache_bake(selected=True)`) — the full-range path for simulation zones.
    /// A failed cache operator is reported as [`crate::error::BlError::PartialMutation`].
    ///
    /// # Errors
    ///
    /// Propagates Python errors from building the context override, and the error from entering the
    /// override, before the operator runs. A failed operator returns [`BlError::PartialMutation`];
    /// if closing the override also fails, [`BlError::PrimaryAndCleanup`] retains both errors. If
    /// the operator succeeds but closing the override fails, that failure is reported as
    /// [`BlError::PartialMutation`].
    fn bake_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Clears all simulation caches on this modifier's object
    /// (`simulation_nodes_cache_delete(selected=True)`). A failed cache operator is reported as
    /// [`crate::error::BlError::PartialMutation`].
    ///
    /// # Errors
    ///
    /// Propagates Python errors from building the context override, and the error from entering the
    /// override, before the operator runs. A failed operator returns [`BlError::PartialMutation`];
    /// if closing the override also fails, [`BlError::PrimaryAndCleanup`] retains both errors. If
    /// the operator succeeds but closing the override fails, that failure is reported as
    /// [`BlError::PartialMutation`].
    fn delete_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()>;
}

impl NodesModifierExt for NodesModifier {
    fn set_input<'py, V: IntoPyObject<'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
        value: V,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = input_item(self, py, key)?;
        // Force VALUE mode so the written value is authoritative even if the input was previously
        // switched to ATTRIBUTE (a value write alone is silently ignored in ATTRIBUTE mode).
        //
        // The `type` flip is committed before the `value` write, so if that write fails (e.g. a
        // type-mismatched value) the flip must be rolled back — otherwise a failed call would
        // silently discard the input's prior ATTRIBUTE binding. Capture the prior mode/binding
        // first and best-effort restore both if the value write errors.
        // Field-capable value sockets expose a `type` enum (VALUE/ATTRIBUTE) and an
        // `attribute_name`; scalar/reference sockets may expose only a VALUE-only `type`. Only
        // force VALUE mode when the toggle exists — reading it unconditionally would spuriously
        // fail for a reference input with no type field.
        let snapshot = snapshot_input(&item, py)?;
        let has_type = snapshot.input_type.is_some();
        let rollback_item = item.clone();
        let tag_modifier = self.bind(py).as_any().clone();
        let rollback_modifier = tag_modifier.clone();
        run_input_mutation(
            "set geometry-nodes modifier input value",
            || access.ensure_live(),
            has_type.then_some(|| {
                item.setattr(intern!(py, "type"), "VALUE")
                    .map_err(Into::into)
            }),
            || {
                item.setattr(intern!(py, "value"), value)
                    .map_err(Into::into)
            },
            move || tag_owner(&tag_modifier),
            move || restore_input_with_tag(&rollback_item, &rollback_modifier, py, snapshot),
        )
    }

    fn input_value<'py, V: for<'a> FromPyObject<'a, 'py>>(
        &self,
        access: SessionAccess<'_, 'py>,
        key: &str,
    ) -> Result<V> {
        let py = access.checked_python()?;
        // `V::Error` is only bound `Into<PyErr>` (not `Into<BlError>`), so `?` cannot convert it
        // directly; route it through `PyErr` (which `BlError` does implement `From` for).
        Ok(input_item(self, py, key)?
            .getattr(intern!(py, "value"))?
            .extract::<V>()
            .map_err(Into::<PyErr>::into)?)
    }

    fn set_input_attribute(
        &self,
        access: SessionAccess<'_, '_>,
        key: &str,
        attribute_name: &str,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = input_item(self, py, key)?;
        let snapshot = snapshot_input(&item, py)?;
        if snapshot.input_type.is_none() || snapshot.attribute_name.is_none() {
            return Err(BlError::ValueError(format!(
                "geometry-nodes modifier input {key:?} does not support attribute mode"
            )));
        }
        let rollback_item = item.clone();
        let tag_modifier = self.bind(py).as_any().clone();
        let rollback_modifier = tag_modifier.clone();
        run_input_mutation(
            "set geometry-nodes modifier input attribute",
            || access.ensure_live(),
            Some(|| {
                item.setattr(intern!(py, "type"), "ATTRIBUTE")
                    .map_err(Into::into)
            }),
            || {
                item.setattr(intern!(py, "attribute_name"), attribute_name)
                    .map_err(Into::into)
            },
            move || tag_owner(&tag_modifier),
            move || restore_input_with_tag(&rollback_item, &rollback_modifier, py, snapshot),
        )
    }

    fn input_uses_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<bool> {
        let py = access.checked_python()?;
        // A scalar/reference input may expose a VALUE-only `type` toggle, but can never be in
        // ATTRIBUTE mode without a corresponding attribute name.
        match input_item(self, py, key)?.getattr(intern!(py, "type")) {
            Ok(mode) => Ok(mode.extract::<String>()? == "ATTRIBUTE"),
            Err(err) if err.is_instance_of::<PyAttributeError>(py) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    fn input_attribute(&self, access: SessionAccess<'_, '_>, key: &str) -> Result<Option<String>> {
        let py = access.checked_python()?;
        let item = input_item(self, py, key)?;
        // A scalar/reference input may expose a VALUE-only `type` toggle, but is never in
        // ATTRIBUTE mode without a corresponding attribute name.
        let mode: String = match item.getattr(intern!(py, "type")) {
            Ok(type_attr) => type_attr.extract()?,
            Err(err) if err.is_instance_of::<PyAttributeError>(py) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        if mode != "ATTRIBUTE" {
            return Ok(None);
        }
        Ok(Some(
            item.getattr(intern!(py, "attribute_name"))?.extract()?,
        ))
    }

    fn bake(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        sync_bakes(py)?;
        let ids = bake_ids(self, py)?;
        let completed_steps = ids.len();
        let (overrides, session_uid, name) = bake_context(self, py)?;
        let mut guard = TempOverride::try_new(access, &overrides)?;
        let primary = run_checked_uncertain_batch(
            "bake geometry-node modifier",
            ids,
            || access.ensure_live(),
            |bake_id| bake_op_single(py, "geometry_node_bake_single", session_uid, &name, bake_id),
        );
        finish_uncertain_with_cleanup(
            "bake geometry-node modifier",
            completed_steps,
            primary,
            guard.close(access),
        )
    }

    fn bake_single(&self, access: SessionAccess<'_, '_>, bake_id: i64) -> Result<()> {
        let py = access.checked_python()?;
        if !(0..=i64::from(i32::MAX)).contains(&bake_id) {
            return Err(BlError::ValueError(format!(
                "geometry-nodes bake_id {bake_id} is outside the supported range 0..={}",
                i32::MAX
            )));
        }
        sync_bakes(py)?;
        let bake_ids = bake_ids(self, py)?;
        validate_bake_id(bake_id, &bake_ids)?;
        let (overrides, session_uid, name) = bake_context(self, py)?;
        let mut guard = TempOverride::try_new(access, &overrides)?;
        let primary =
            run_uncertain_batch("bake single geometry-node entry", [bake_id], |bake_id| {
                bake_op_single(py, "geometry_node_bake_single", session_uid, &name, bake_id)
            });
        finish_uncertain_with_cleanup(
            "bake single geometry-node entry",
            1,
            primary,
            guard.close(access),
        )
    }

    fn delete_bakes(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        sync_bakes(py)?;
        let ids = bake_ids(self, py)?;
        let completed_steps = ids.len();
        let (overrides, session_uid, name) = bake_context(self, py)?;
        let mut guard = TempOverride::try_new(access, &overrides)?;
        let primary = run_checked_uncertain_batch(
            "delete geometry-node modifier bakes",
            ids,
            || access.ensure_live(),
            |bake_id| {
                bake_op_single(
                    py,
                    "geometry_node_bake_delete_single",
                    session_uid,
                    &name,
                    bake_id,
                )
            },
        );
        finish_uncertain_with_cleanup(
            "delete geometry-node modifier bakes",
            completed_steps,
            primary,
            guard.close(access),
        )
    }

    fn bake_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        let (overrides, ..) = bake_context(self, py)?;
        let mut guard = TempOverride::try_new(access, &overrides)?;
        let primary = run_uncertain_batch("bake geometry-node simulations", [()], |()| {
            sim_op(py, "simulation_nodes_cache_bake")
        });
        finish_uncertain_with_cleanup(
            "bake geometry-node simulations",
            1,
            primary,
            guard.close(access),
        )
    }

    fn delete_simulations(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        let (overrides, ..) = bake_context(self, py)?;
        let mut guard = TempOverride::try_new(access, &overrides)?;
        let primary = run_uncertain_batch("delete geometry-node simulations", [()], |()| {
            sim_op(py, "simulation_nodes_cache_delete")
        });
        finish_uncertain_with_cleanup(
            "delete geometry-node simulations",
            1,
            primary,
            guard.close(access),
        )
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    use crate::types::objects::mesh_geometry::EvaluatedMeshReservation;
    use crate::utils::test_tracing;
    use pyo3::prelude::PyModule;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct RecordingInput {
        input_type: Option<&'static str>,
        value: i32,
        attribute_name: Option<&'static str>,
    }

    #[derive(Default)]
    struct FailureControl {
        attempt: usize,
        fail_at: Option<usize>,
        rollback_order: Vec<&'static str>,
    }

    fn attempted_step(control: &RefCell<FailureControl>, apply: impl FnOnce()) -> Result<()> {
        let attempt = control.borrow().attempt;
        control.borrow_mut().attempt += 1;
        apply();
        if control.borrow().fail_at == Some(attempt) {
            Err(BlError::ValueError(format!("step {attempt} failed")))
        } else {
            Ok(())
        }
    }

    fn messages(error: &BlError, output: &mut Vec<String>) {
        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                messages(primary, output);
                messages(cleanup, output);
            }
            other @ (BlError::BuilderUninitializedFieldError(_)
            | BlError::DependencyError(_)
            | BlError::IoError(_)
            | BlError::PyError(_)
            | BlError::TypeError(_)
            | BlError::ResourceClosed { .. }
            | BlError::WrongOwner { .. }
            | BlError::StaleDocument { .. }
            | BlError::PrimaryAndValidation { .. }
            | BlError::PartialMutation { .. }
            | BlError::OperatorOutcome(_)
            | BlError::OperatorAdapter(_)
            | BlError::ValueError(_)) => output.push(other.to_string()),
        }
    }

    fn fake_input_and_modifier<'py>(
        py: Python<'py>,
        fail_tag_calls: &[usize],
    ) -> Result<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
        let module = PyModule::from_code(
            py,
            c"class Input:
    def __init__(self):
        object.__setattr__(self, 'name', 'Socket_1')
        object.__setattr__(self, 'value', 7)
        object.__setattr__(self, 'type', 'ATTRIBUTE')
        object.__setattr__(self, 'attribute_name', 'old')
        object.__setattr__(self, '_restore_failures', set())
    def fail_restores(self, *fields):
        object.__setattr__(self, '_restore_failures', set(fields))
    def __setattr__(self, key, value):
        if key in object.__getattribute__(self, '_restore_failures'):
            raise RuntimeError('restore ' + key + ' failed')
        object.__setattr__(self, key, value)

class Modifier:
    def __init__(self, fail_tag_calls):
        object.__setattr__(self, '_fail_tag_calls', set(fail_tag_calls))
        object.__setattr__(self, 'tag_calls', 0)
        object.__setattr__(self, 'id_data', self)
    def update_tag(self):
        call = object.__getattribute__(self, 'tag_calls')
        object.__setattr__(self, 'tag_calls', call + 1)
        if call in object.__getattribute__(self, '_fail_tag_calls'):
            raise RuntimeError('retag failed')
",
            c"modifier_transaction_test.py",
            c"modifier_transaction_test",
        )?;
        let item = module.getattr(intern!(py, "Input"))?.call0()?;
        let modifier = module
            .getattr(intern!(py, "Modifier"))?
            .call1((fail_tag_calls.to_vec(),))?;
        Ok((item, modifier))
    }

    #[test]
    fn python_tag_failure_is_partial_and_rollback_retags() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (item, modifier) = fake_input_and_modifier(py, &[0])?;
            let snapshot = snapshot_input(&item, py)?;
            let prepare_item = item.clone();
            let mutate_item = item.clone();
            let tag_modifier = modifier.clone();
            let rollback_item = item.clone();
            let rollback_modifier = modifier.clone();
            let error = run_input_mutation(
                "record input tag",
                || Ok(()),
                Some(move || {
                    prepare_item
                        .setattr(intern!(py, "type"), "VALUE")
                        .map_err(Into::into)
                }),
                move || {
                    mutate_item
                        .setattr(intern!(py, "value"), 99)
                        .map_err(Into::into)
                },
                move || tag_owner(&tag_modifier),
                move || restore_input_with_tag(&rollback_item, &rollback_modifier, py, snapshot),
            )
            .expect_err("tag failure must fail");

            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "record input tag",
                        completed_steps: 2,
                        ..
                    }
                ),
                "tag failure must report two completed mutation steps"
            );
            assert_eq!(item.getattr(intern!(py, "value"))?.extract::<i32>()?, 7);
            assert_eq!(
                item.getattr(intern!(py, "type"))?.extract::<String>()?,
                "ATTRIBUTE"
            );
            assert_eq!(
                item.getattr(intern!(py, "attribute_name"))?
                    .extract::<String>()?,
                "old"
            );
            assert_eq!(
                modifier
                    .getattr(intern!(py, "tag_calls"))?
                    .extract::<usize>()?,
                2,
                "rollback must retag after the failed primary tag"
            );
            Ok(())
        })
        .expect("fake Python modifier must run");
    }

    #[test]
    fn bake_sync_invalidates_reservations_only_after_update_dispatch() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            fn reserve_error(epoch: u64, owner: i64, object: usize) -> BlError {
                match EvaluatedMeshReservation::reserve(epoch, owner, object) {
                    Err(error) => error,
                    Ok(reservation) => {
                        drop(reservation);
                        panic!("reservation for ({epoch}, {owner}, {object}) unexpectedly succeeded")
                    }
                }
            }

            let fake_bpy = PyModule::from_code(
                py,
                c"class ViewLayer:\n    def __init__(self):\n        self.calls = 0\n        self.fail = False\n    def update(self):\n        self.calls += 1\n        if self.fail:\n            raise RuntimeError('view-layer update failed')\n\nclass Context:\n    pass\n\nclass MissingUpdate:\n    pass\n\ncontext = Context()\ncontext.view_layer = ViewLayer()\nmissing_update = MissingUpdate()\n",
                c"bake_sync_test.py",
                c"bake_sync_test",
            )?;
            let modules = py.import(intern!(py, "sys"))?.getattr(intern!(py, "modules"))?;
            let previous_bpy = modules.call_method1(intern!(py, "get"), ("bpy",))?;
            modules.set_item("bpy", &fake_bpy)?;

            let result = (|| -> Result<()> {
                let context = fake_bpy.getattr(intern!(py, "context"))?;
                let view_layer = context.getattr(intern!(py, "view_layer"))?;

                let success_key = (0xba6e_0001, 0xba6e_0001_usize);
                let successful_reservation =
                    EvaluatedMeshReservation::reserve(0xba6e_0001, success_key.0, success_key.1)?;
                sync_bakes(py)?;
                let error = reserve_error(0xba6e_0001, success_key.0, success_key.1);
                assert!(matches!(
                    error,
                    BlError::ValueError(message)
                        if message == "evaluated mesh reservation was invalidated by a dependency-graph change"
                ), "successful bake sync must invalidate the reservation");
                drop(successful_reservation);

                view_layer.setattr(intern!(py, "fail"), true)?;
                let failure_key = (0xba6e_0002, 0xba6e_0002_usize);
                let failed_reservation =
                    EvaluatedMeshReservation::reserve(0xba6e_0002, failure_key.0, failure_key.1)?;
                let error = sync_bakes(py).expect_err("the fake update must fail");
                assert!(matches!(error, BlError::PyError(error) if error.to_string().contains("view-layer update failed")), "view-layer update failure must be preserved");
                let error = reserve_error(0xba6e_0002, failure_key.0, failure_key.1);
                assert!(matches!(
                    error,
                    BlError::ValueError(message)
                        if message == "evaluated mesh reservation was invalidated by a dependency-graph change"
                ), "failed update dispatch must invalidate the reservation");
                drop(failed_reservation);

                context.delattr(intern!(py, "view_layer"))?;
                let lookup_key = (0xba6e_0003, 0xba6e_0003_usize);
                let lookup_reservation =
                    EvaluatedMeshReservation::reserve(0xba6e_0003, lookup_key.0, lookup_key.1)?;
                assert!(sync_bakes(py).is_err(), "view-layer lookup must fail");
                let error = reserve_error(0xba6e_0003, lookup_key.0, lookup_key.1);
                assert!(matches!(error, BlError::ValueError(message) if message.contains("outstanding")), "view-layer lookup failure must preserve the reservation");
                drop(lookup_reservation);

                context.setattr(
                    intern!(py, "view_layer"),
                    fake_bpy.getattr(intern!(py, "missing_update"))?,
                )?;
                let method_key = (0xba6e_0004, 0xba6e_0004_usize);
                let method_reservation =
                    EvaluatedMeshReservation::reserve(0xba6e_0004, method_key.0, method_key.1)?;
                assert!(sync_bakes(py).is_err(), "update method lookup must fail");
                let error = reserve_error(0xba6e_0004, method_key.0, method_key.1);
                assert!(matches!(error, BlError::ValueError(message) if message.contains("outstanding")), "update lookup failure must preserve the reservation");
                drop(method_reservation);

                assert_eq!(view_layer.getattr(intern!(py, "calls"))?.extract::<usize>()?, 2);
                Ok(())
            })();

            if previous_bpy.is_none() {
                modules.del_item("bpy")?;
            } else {
                modules.set_item("bpy", previous_bpy)?;
            }
            result
        })
        .expect("fake Python view layer must run");
    }

    #[test]
    fn python_restore_and_retag_errors_are_all_preserved() {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (item, modifier) = fake_input_and_modifier(py, &[0])?;
            let snapshot = snapshot_input(&item, py)?;
            let mutate_item = item.clone();
            let rollback_item = item.clone();
            let rollback_modifier = modifier.clone();
            let error = run_input_mutation(
                "record input restore",
                || Ok(()),
                None::<fn() -> Result<()>>,
                move || {
                    mutate_item
                        .setattr(intern!(py, "value"), 99)
                        .map_err(BlError::from)?;
                    mutate_item.call_method1(
                        intern!(py, "fail_restores"),
                        ("value", "attribute_name", "type"),
                    )?;
                    Err(BlError::ValueError("primary value failed".to_owned()))
                },
                || Ok(()),
                move || restore_input_with_tag(&rollback_item, &rollback_modifier, py, snapshot),
            )
            .expect_err("mutation failure must fail");

            let mut diagnostics = Vec::new();
            messages(&error, &mut diagnostics);
            assert!(
                diagnostics
                    .iter()
                    .any(|message| message.contains("primary value failed")),
                "primary mutation error must be preserved"
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|message| message.contains("restore value failed")),
                "value restore error must be preserved"
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|message| message.contains("restore attribute_name failed")),
                "attribute-name restore error must be preserved"
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|message| message.contains("restore type failed")),
                "type restore error must be preserved"
            );
            assert!(
                diagnostics
                    .iter()
                    .any(|message| message.contains("retag failed")),
                "rollback retag error must be preserved"
            );
            assert!(
                matches!(
                    error,
                    BlError::PrimaryAndCleanup { primary, .. }
                        if matches!(
                            *primary,
                            BlError::PartialMutation {
                                operation: "record input restore",
                                completed_steps: 0,
                                ..
                            }
                        )
                ),
                "primary mutation and cleanup errors must both be reported"
            );
            assert_eq!(
                modifier
                    .getattr(intern!(py, "tag_calls"))?
                    .extract::<usize>()?,
                1,
                "rollback must attempt retag even when every field restore fails"
            );
            Ok(())
        })
        .expect("fake Python modifier must run");
    }

    #[test]
    fn value_plan_restores_field_and_reference_inputs_at_every_failure() {
        let _python = test_tracing::python_test_lock();
        for (has_type, steps) in [(true, 3), (false, 2)] {
            for fail_at in 0..steps {
                let before = RecordingInput {
                    input_type: has_type.then_some("ATTRIBUTE"),
                    value: 7,
                    attribute_name: has_type.then_some("old"),
                };
                let state = Rc::new(RefCell::new(before.clone()));
                let control = Rc::new(RefCell::new(FailureControl {
                    fail_at: Some(fail_at),
                    ..FailureControl::default()
                }));

                let prepare_state = Rc::clone(&state);
                let prepare_control = Rc::clone(&control);
                let value_state = Rc::clone(&state);
                let value_control = Rc::clone(&control);
                let tag_control = Rc::clone(&control);
                let rollback_state = Rc::clone(&state);
                let rollback_control = Rc::clone(&control);
                let rollback_snapshot = before.clone();
                let result = run_input_mutation(
                    "record value input",
                    || Ok(()),
                    has_type.then_some(move || {
                        attempted_step(&prepare_control, || {
                            prepare_state.borrow_mut().input_type = Some("VALUE");
                        })
                    }),
                    move || {
                        attempted_step(&value_control, || {
                            value_state.borrow_mut().value = 99;
                        })
                    },
                    move || attempted_step(&tag_control, || {}),
                    move || {
                        rollback_control.borrow_mut().rollback_order.push("restore");
                        *rollback_state.borrow_mut() = rollback_snapshot;
                        Ok(())
                    },
                );

                assert!(result.is_err(), "failure {fail_at} must fail");
                assert_eq!(*state.borrow(), before, "failure {fail_at}");
                assert_eq!(control.borrow().rollback_order, ["restore"]);
            }
        }
    }

    #[test]
    fn attribute_plan_restores_exact_state_at_every_failure() {
        let _python = test_tracing::python_test_lock();
        for fail_at in 0..3 {
            let before = RecordingInput {
                input_type: Some("VALUE"),
                value: 7,
                attribute_name: Some("old"),
            };
            let state = Rc::new(RefCell::new(before.clone()));
            let control = Rc::new(RefCell::new(FailureControl {
                fail_at: Some(fail_at),
                ..FailureControl::default()
            }));
            let prepare_state = Rc::clone(&state);
            let prepare_control = Rc::clone(&control);
            let attribute_state = Rc::clone(&state);
            let attribute_control = Rc::clone(&control);
            let tag_control = Rc::clone(&control);
            let rollback_state = Rc::clone(&state);
            let rollback_control = Rc::clone(&control);
            let rollback_snapshot = before.clone();

            let result = run_input_mutation(
                "record attribute input",
                || Ok(()),
                Some(move || {
                    attempted_step(&prepare_control, || {
                        prepare_state.borrow_mut().input_type = Some("ATTRIBUTE");
                    })
                }),
                move || {
                    attempted_step(&attribute_control, || {
                        attribute_state.borrow_mut().attribute_name = Some("new");
                    })
                },
                move || attempted_step(&tag_control, || {}),
                move || {
                    rollback_control.borrow_mut().rollback_order.push("restore");
                    *rollback_state.borrow_mut() = rollback_snapshot;
                    Ok(())
                },
            );

            assert!(result.is_err(), "failure {fail_at} must fail");
            assert_eq!(*state.borrow(), before, "failure {fail_at}");
            assert_eq!(control.borrow().rollback_order, ["restore"]);
        }
    }

    #[test]
    fn input_plan_preserves_every_restore_error() {
        let _python = test_tracing::python_test_lock();
        let error = run_input_mutation(
            "record input",
            || Ok(()),
            Some(|| Ok(())),
            || Err(BlError::ValueError("value failed".to_owned())),
            || Ok(()),
            || {
                python_helpers::finish_with_cleanup(
                    Err(BlError::ValueError("restore value failed".to_owned())),
                    Err(BlError::ValueError("restore type failed".to_owned())),
                )
            },
        )
        .expect_err("mutation must fail");

        let mut diagnostics = Vec::new();
        messages(&error, &mut diagnostics);
        assert_eq!(diagnostics.len(), 3);
        assert!(
            diagnostics[0].contains("value failed"),
            "primary value error must be first"
        );
        assert!(
            diagnostics[1].contains("restore value failed"),
            "value restore error must be second"
        );
        assert!(
            diagnostics[2].contains("restore type failed"),
            "type restore error must be third"
        );
    }

    #[test]
    fn bake_batch_reports_partial_state_after_each_failed_id() {
        for fail_at in 0..3_i64 {
            let mut attempted = Vec::new();
            let error = run_uncertain_batch("record geometry-node bake", 0_i64..3, |bake_id| {
                attempted.push(bake_id);
                if bake_id == fail_at {
                    Err(BlError::ValueError(format!("bake {bake_id} failed")))
                } else {
                    Ok(())
                }
            })
            .expect_err("a failed bake entry must report a partial mutation");

            assert_eq!(attempted, (0..=fail_at).collect::<Vec<_>>());
            assert!(
                matches!(
                    error,
                    BlError::PartialMutation {
                        operation: "record geometry-node bake",
                        completed_steps,
                        ..
                    } if usize::try_from(fail_at) == Ok(completed_steps)
                ),
                "failed bake ID {fail_at} must report completed steps"
            );
        }
    }

    #[test]
    fn bake_batch_stops_when_runtime_invalidates_after_an_operator_call() {
        let valid = Cell::new(true);
        let mut attempted = Vec::new();
        let error = run_checked_uncertain_batch(
            "record geometry-node bake",
            0_i64..3,
            || {
                if valid.get() {
                    Ok(())
                } else {
                    Err(BlError::DependencyError("runtime invalidated".to_owned()))
                }
            },
            |bake_id| {
                attempted.push(bake_id);
                valid.set(false);
                Ok(())
            },
        )
        .expect_err("invalidated runtime must stop the remaining bake calls");

        assert_eq!(attempted, [0]);
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "record geometry-node bake",
                    completed_steps: 1,
                    source,
                } if matches!(&*source, BlError::DependencyError(message) if message == "runtime invalidated")
            ),
            "runtime invalidation must report partial bake mutation"
        );
    }

    #[test]
    fn successful_uncertain_cache_cleanup_failure_is_partial() {
        let error = finish_uncertain_with_cleanup(
            "record geometry-node bake",
            3,
            Ok(()),
            Err(BlError::ValueError("override close failed".to_owned())),
        )
        .expect_err("cleanup failure after cache writes must not look reversible");
        assert!(
            matches!(
                error,
                BlError::PartialMutation {
                    operation: "record geometry-node bake",
                    completed_steps: 3,
                    source,
                } if matches!(&*source, BlError::ValueError(message) if message == "override close failed")
            ),
            "cleanup failure after cache writes must report partial mutation"
        );

        let error = finish_uncertain_with_cleanup(
            "record empty bake",
            0,
            Ok(()),
            Err(BlError::ValueError("override close failed".to_owned())),
        )
        .expect_err("cleanup-only failure with no cache mutation remains ordinary");
        assert!(
            matches!(
                error,
                BlError::ValueError(message) if message == "override close failed"
            ),
            "cleanup-only failure must remain an ordinary value error"
        );

        let error = finish_uncertain_with_cleanup::<()>(
            "record geometry-node bake",
            2,
            Err(BlError::PartialMutation {
                operation: "record geometry-node bake",
                completed_steps: 1,
                source: Box::new(BlError::ValueError("entry failed".to_owned())),
            }),
            Err(BlError::ValueError("override close failed".to_owned())),
        )
        .expect_err("primary and cleanup failures must both survive");
        let mut diagnostics = Vec::new();
        messages(&error, &mut diagnostics);
        assert!(
            diagnostics
                .iter()
                .any(|message| message.contains("entry failed")),
            "failed bake entry must be preserved"
        );
        assert!(
            diagnostics
                .iter()
                .any(|message| message.contains("override close failed")),
            "override cleanup failure must be preserved"
        );
        assert!(
            matches!(error, BlError::PrimaryAndCleanup { .. }),
            "primary and cleanup failures must be combined"
        );
    }
}
