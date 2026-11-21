//! Live round-trip for armature/bones — run one-test-per-process in the bpy container
//! (`bpy` is thread-bound). Compile-verified locally with `--no-run`.

#[cfg(test)]
mod tests {
    // Exercise the public prelude as downstream integration tests commonly import it.
    use blr::prelude::*;
    use pyo3::prelude::Python;
    use pyo3::types::PyAnyMethods;

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn armature_round_trip() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let data = py
                .import(pyo3::intern!(py, "bpy"))
                .expect("bpy")
                .getattr(pyo3::intern!(py, "data"))
                .expect("data");
            let objects = data.getattr(pyo3::intern!(py, "objects")).expect("objects");
            let armatures = data
                .getattr(pyo3::intern!(py, "armatures"))
                .expect("armatures");
            let object_count = objects.len().expect("object count");
            let armature_count = armatures.len().expect("armature count");
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )
            .expect("cube");
            let depsgraph = bpy::evaluated_depsgraph_get(py).expect("depsgraph");
            let mut evaluated_mesh = cube
                .evaluated_mesh(access, &depsgraph)
                .expect("evaluated mesh");
            let armature = Object::try_new_armature(access, [0.0; 3], [0.0; 3]).expect("armature");
            assert!(
                matches!(
                    evaluated_mesh.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "evaluated mesh access rejects an invalidated mesh"
            );
            assert!(
                evaluated_mesh.close(access).is_err(),
                "evaluated mesh rejects repeated cleanup"
            );
            armature.set_active(access).expect("armature active");
            armature
                .set_mode(access, Object_mode::Edit)
                .expect("armature edit mode");
            armature
                .set_mode(access, Object_mode::Object)
                .expect("armature object mode");
            assert_eq!(
                objects.len().expect("objects after create"),
                object_count + 2
            );
            assert_eq!(
                armatures.len().expect("armatures after create"),
                armature_count + 1
            );
            assert!(
                armature.bones(access).expect("initial bones").is_empty(),
                "new armature starts with no bones"
            );

            // A two-bone skeleton: child parented to root.
            armature
                .add_bones(
                    access,
                    &[
                        BoneSpec {
                            name: "root".into(),
                            head: [0.0, 0.0, 0.0],
                            tail: [0.0, 1.0, 0.0],
                            ..Default::default()
                        },
                        BoneSpec {
                            name: "child".into(),
                            head: [0.0, 1.0, 0.0],
                            tail: [0.0, 2.0, 0.0],
                            parent: Some("root".into()),
                            ..Default::default()
                        },
                    ],
                )
                .expect("create bones");

            assert_eq!(armature.bones(access).expect("bones").len(), 2);
            assert!(
                armature
                    .bone(access, "root")
                    .expect("root lookup")
                    .is_some(),
                "root bone lookup finds the root bone"
            );

            let child = armature
                .bone(access, "child")
                .expect("child lookup")
                .expect("child exists");
            let parent = child
                .parent(py)
                .expect("child parent")
                .expect("child bone is parented");
            assert_eq!(parent.name(py).expect("parent name"), "root");

            // None-safe parent walk: child -> root -> None.
            let child_parent = armature
                .bone_parent(access, &child)
                .expect("child parent")
                .expect("child has a parent");
            assert_eq!(child_parent.name(py).expect("name"), "root");
            let root = armature
                .bone(access, "root")
                .expect("root lookup")
                .expect("root exists");
            assert!(
                armature
                    .bone_parent(access, &root)
                    .expect("root parent")
                    .is_none(),
                "root bone has no parent"
            );
            // The generated nullable-pointer getter itself: an unparented ROOT bone reads back
            // as Ok(None) (previously an extraction Err on Python None).
            assert!(
                root.parent(py)
                    .expect("root parent (generated getter)")
                    .is_none(),
                "generated root parent getter returns none"
            );

            let head = child.head_local(py).expect("head_local");
            for (got, want) in head.iter().zip([0.0, 1.0, 0.0].iter()) {
                assert!(
                    (got - want).abs() < 1e-5,
                    "head_local: got {got} want {want}"
                );
            }

            assert!(
                armature
                    .bone(access, "Nope")
                    .expect("missing lookup")
                    .is_none(),
                "missing bone lookup returns none"
            );

            // A zero-length bone (head == tail) -> ValueError BEFORE entering edit mode.
            let zero = armature.add_bones(
                access,
                &[BoneSpec {
                    name: "degenerate".into(),
                    head: [0.0, 0.0, 0.0],
                    tail: [0.0, 0.0, 0.0],
                    ..Default::default()
                }],
            );
            assert!(
                matches!(zero, Err(BlError::ValueError(_))),
                "zero-length bone must be rejected with ValueError, got: {zero:?}"
            );
            // Armature must still be intact (2 bones, not 3).
            assert_eq!(
                armature
                    .bones(access)
                    .expect("bones after zero-length rejection")
                    .len(),
                2,
                "armature must be untouched after zero-length rejection"
            );

            // An unknown parent is rejected before Edit Mode and leaves the armature unchanged.
            let bad = armature.add_bones(
                access,
                &[BoneSpec {
                    name: "orphan".into(),
                    head: [0.0, 0.0, 0.0],
                    tail: [0.0, 1.0, 0.0],
                    parent: Some("ghost".into()),
                    ..Default::default()
                }],
            );
            assert!(
                matches!(&bad, Err(BlError::ValueError(_))),
                "unknown parent must fail before mutation: {bad:?}"
            );
            assert_eq!(
                armature
                    .bones(access)
                    .expect("bones after bad parent")
                    .len(),
                2
            );
            let mode: String = armature
                .bind(py)
                .getattr(pyo3::intern!(py, "mode"))
                .expect("mode attr")
                .extract()
                .expect("mode string");
            assert_eq!(mode, "OBJECT", "edit-mode guard must restore Object mode");

            let bone_snapshot = || {
                let mut snapshot: Vec<_> = armature
                    .bones(access)
                    .expect("snapshot bones")
                    .into_iter()
                    .map(|bone| {
                        (
                            bone.bind(py)
                                .call_method0(pyo3::intern!(py, "as_pointer"))
                                .expect("bone RNA identity")
                                .extract::<usize>()
                                .expect("bone RNA pointer"),
                            bone.name(py).expect("bone name"),
                            bone.head_local(py).expect("bone head"),
                            bone.tail_local(py).expect("bone tail"),
                            bone.matrix_local(py).expect("bone local matrix"),
                            bone.parent(py)
                                .expect("bone parent")
                                .map(|parent| parent.name(py).expect("parent name")),
                        )
                    })
                    .collect();
                snapshot.sort_by(|left, right| left.1.cmp(&right.1));
                snapshot
            };
            let bones_before_invalid_plans = bone_snapshot();

            let invalid_plans = vec![
                (
                    "empty name",
                    vec![BoneSpec {
                        name: String::new(),
                        ..Default::default()
                    }],
                ),
                (
                    "duplicate incoming names",
                    vec![
                        BoneSpec {
                            name: "duplicate".into(),
                            ..Default::default()
                        },
                        BoneSpec {
                            name: "duplicate".into(),
                            head: [0.0, 1.0, 0.0],
                            tail: [0.0, 2.0, 0.0],
                            ..Default::default()
                        },
                    ],
                ),
                (
                    "existing-name collision",
                    vec![BoneSpec {
                        name: "root".into(),
                        ..Default::default()
                    }],
                ),
                (
                    "self parent",
                    vec![BoneSpec {
                        name: "self_parent".into(),
                        parent: Some("self_parent".into()),
                        ..Default::default()
                    }],
                ),
                (
                    "parent cycle",
                    vec![
                        BoneSpec {
                            name: "cycle_a".into(),
                            parent: Some("cycle_b".into()),
                            ..Default::default()
                        },
                        BoneSpec {
                            name: "cycle_b".into(),
                            parent: Some("cycle_a".into()),
                            head: [0.0, 1.0, 0.0],
                            tail: [0.0, 2.0, 0.0],
                            ..Default::default()
                        },
                    ],
                ),
                (
                    "non-finite coordinate",
                    vec![BoneSpec {
                        name: "non_finite".into(),
                        head: [f64::NAN, 0.0, 0.0],
                        ..Default::default()
                    }],
                ),
                (
                    "finite coordinate outside Blender float range",
                    vec![BoneSpec {
                        name: "oversized_coordinate".into(),
                        tail: [0.0, f64::from(f32::MAX) * 2.0, 0.0],
                        ..Default::default()
                    }],
                ),
            ];

            for (case, plan) in invalid_plans {
                let result = armature.add_bones(access, &plan);
                assert!(
                    matches!(result, Err(BlError::ValueError(_))),
                    "{case} must fail before mutation: {result:?}"
                );
                assert_eq!(
                    armature
                        .bones(access)
                        .expect("bones after invalid plan")
                        .len(),
                    2,
                    "{case} mutated the armature"
                );
                assert_eq!(
                    bone_snapshot(),
                    bones_before_invalid_plans,
                    "{case} changed existing bone identities or data"
                );
                let mode: String = armature
                    .bind(py)
                    .getattr(pyo3::intern!(py, "mode"))
                    .expect("mode attr")
                    .extract()
                    .expect("mode string");
                assert_eq!(mode, "OBJECT", "{case} entered or retained Edit Mode");
            }
        });
    }

    #[test]
    #[ignore = "requires a live bpy interpreter; run in the bpy container"]
    fn bone_endpoints_follow_blender_float_storage_precision() {
        Python::initialize();
        Python::attach(|py| {
            let session = BlenderSession::from_attached(py).expect("session");
            let _blend = BlendProject::empty(&session).expect("factory reset");
            let access = session.access(py).expect("access");
            let armature = Object::try_new_armature(access, [0.0; 3], [0.0; 3]).expect("armature");

            armature
                .add_bones(
                    access,
                    &[BoneSpec {
                        name: "tiny_distinct".into(),
                        head: [0.0; 3],
                        tail: [0.0, 1e-8, 0.0],
                        ..Default::default()
                    }],
                )
                .expect("distinct tiny endpoints pass preflight");
            assert!(
                armature
                    .bone(access, "tiny_distinct")
                    .expect("tiny bone lookup")
                    .is_some(),
                "tiny distinct bone remains present"
            );

            let before = armature
                .bones(access)
                .expect("bones before rounded rejection");
            let rounded = armature.add_bones(
                access,
                &[BoneSpec {
                    name: "rounded_together".into(),
                    head: [1e8, 0.0, 0.0],
                    tail: [1e8 + 1.0, 0.0, 0.0],
                    ..Default::default()
                }],
            );
            assert!(
                matches!(rounded, Err(BlError::ValueError(_))),
                "coincident stored endpoints must fail preflight: {rounded:?}"
            );
            assert_eq!(
                armature.bones(access).expect("bones after rejection").len(),
                before.len(),
                "rounded endpoints mutated the armature"
            );
        });
    }
}
